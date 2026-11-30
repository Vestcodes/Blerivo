use std::mem::take;
use std::ops::RangeInclusive;

use super::features::{F7_HEART_RATE, FIVE_MINUTE_VITAL_BLOCKS, PER_MINUTE_VITALS};
use super::frame::{date_at, unexpected};
use super::history::{BlockEnd, BlockStep, block_samples, history_request};
use super::{Command, Error, FeatureBits};
use crate::readings::{HeartRateSample, InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDate, LocalDateTime, MinuteOfDay, UtcOffset};

const E6_HEART_RATE: u8 = 0xE6;
const F7_HEART_RATE_COMMAND: u8 = 0xF7;
const RECORDS: u8 = 0xFA;
const PER_MINUTE: u8 = 0xEA;
const END: u8 = 0xFD;
const E6_RECORD_LENGTH: usize = 8;
const E6_DATE_OFFSET: usize = 1;
const E6_HOUR_OFFSET: usize = 5;
const E6_MINUTE_OFFSET: usize = 6;
const E6_BPM_OFFSET: usize = 7;
const F7_BLOCK_LENGTH: usize = 18;
const F7_END_OFFSET: usize = 1;
const F7_BPM_OFFSET: usize = 6;
/// The vendor drops heart rates outside this range.
const VALID_BPM: RangeInclusive<u8> = 41..=199;

/// The heart-rate history layout the feature bits pick: e6 or f7, then records (fa) or per-minute chunks (ea).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeartRateFormat {
    /// One e6 frame per reading.
    E6Records,
    /// f7 frames of twelve readings ending at an hour.
    F7Blocks,
    /// Requested as e6 ea; the facts document per-minute replies only as f7 ea packets.
    E6PerMinute,
    /// f7 ea packets of one reading per minute.
    F7PerMinute,
}

impl From<&FeatureBits> for HeartRateFormat {
    fn from(features: &FeatureBits) -> Self {
        match (features.has(F7_HEART_RATE), features.has(PER_MINUTE_VITALS)) {
            (false, false) => HeartRateFormat::E6Records,
            (true, false) => HeartRateFormat::F7Blocks,
            (false, true) => HeartRateFormat::E6PerMinute,
            (true, true) => HeartRateFormat::F7PerMinute,
        }
    }
}

impl HeartRateFormat {
    fn command(self) -> u8 {
        match self {
            HeartRateFormat::E6Records | HeartRateFormat::E6PerMinute => E6_HEART_RATE,
            HeartRateFormat::F7Blocks | HeartRateFormat::F7PerMinute => F7_HEART_RATE_COMMAND,
        }
    }

    fn sub_command(self) -> u8 {
        match self {
            HeartRateFormat::E6Records | HeartRateFormat::F7Blocks => RECORDS,
            HeartRateFormat::E6PerMinute | HeartRateFormat::F7PerMinute => PER_MINUTE,
        }
    }
}

/// The start keeps its hour and minute when the watch takes one.
pub fn heart_rate_history_request(features: &FeatureBits, since: LocalDateTime) -> Command {
    let format = HeartRateFormat::from(features);
    Command::main(history_request(
        features,
        &[format.command(), format.sub_command()],
        since,
    ))
}

/// One e6 reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateRecord {
    pub date: LocalDate,
    pub sample: HeartRateSample,
}

/// Collects e6 readings until e6 fd, dropping those outside 41 to 199 bpm.
#[derive(Debug, Default)]
pub struct HeartRateRecordSync {
    records: Vec<HeartRateRecord>,
}

impl HeartRateRecordSync {
    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<HeartRateRecord>>, Error> {
        match frame {
            [E6_HEART_RATE, END, ..] => Ok(Some(take(&mut self.records))),
            [E6_HEART_RATE, ..] if frame.len() == E6_RECORD_LENGTH => {
                self.records.extend(e6_record(frame));
                Ok(None)
            }
            _ => Err(unexpected(frame)),
        }
    }
}

fn e6_record(frame: &[u8]) -> Option<HeartRateRecord> {
    valid_bpm(frame[E6_BPM_OFFSET]).map(|bpm| HeartRateRecord {
        date: date_at(frame, E6_DATE_OFFSET),
        sample: HeartRateSample {
            starts_at: MinuteOfDay::at(
                u16::from(frame[E6_HOUR_OFFSET]),
                u16::from(frame[E6_MINUTE_OFFSET]),
            ),
            bpm,
        },
    })
}

/// Twelve readings, earliest first, the last stamped at `end`; `None` is a reading outside 41 to 199 bpm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateBlock {
    pub end: BlockEnd,
    pub step: BlockStep,
    pub bpm: Vec<Option<u8>>,
}

/// Collects f7 blocks until f7 fd; other f7 frames, such as 9-byte resting rates, are not part of it.
#[derive(Debug)]
pub struct HeartRateBlockSync {
    step: BlockStep,
    blocks: Vec<HeartRateBlock>,
}

impl HeartRateBlockSync {
    pub fn new(features: &FeatureBits) -> Self {
        HeartRateBlockSync {
            step: BlockStep::five_minutes_with(features, FIVE_MINUTE_VITAL_BLOCKS),
            blocks: Vec::new(),
        }
    }

    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<HeartRateBlock>>, Error> {
        match frame {
            [F7_HEART_RATE_COMMAND, END, ..] => Ok(Some(take(&mut self.blocks))),
            [F7_HEART_RATE_COMMAND, ..] if frame.len() == F7_BLOCK_LENGTH => {
                self.blocks.push(HeartRateBlock {
                    end: BlockEnd::at(frame, F7_END_OFFSET),
                    step: self.step,
                    bpm: frame[F7_BPM_OFFSET..]
                        .iter()
                        .map(|&bpm| valid_bpm(bpm))
                        .collect(),
                });
                Ok(None)
            }
            _ => Err(unexpected(frame)),
        }
    }
}

/// e6 records carry no slot length, so only blocks become samples.
pub fn heart_rate_block_samples(
    blocks: &[HeartRateBlock],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    blocks
        .iter()
        .map(|block| {
            let measurements = block
                .bpm
                .iter()
                .map(|bpm| bpm.map(|bpm| Measurement::HeartRate { bpm }));
            block_samples(block.end, block.step, measurements, offset)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|samples| samples.concat())
}

pub(super) fn valid_bpm(bpm: u8) -> Option<u8> {
    VALID_BPM.contains(&bpm).then_some(bpm)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };

    #[test]
    fn picks_each_of_the_four_heart_rate_formats() {
        let formats = [
            FeatureBits::default(),
            FeatureBits::with(&[F7_HEART_RATE]),
            FeatureBits::with(&[PER_MINUTE_VITALS]),
            FeatureBits::with(&[F7_HEART_RATE, PER_MINUTE_VITALS]),
        ]
        .map(|features| HeartRateFormat::from(&features));

        assert_eq!(
            formats,
            [
                HeartRateFormat::E6Records,
                HeartRateFormat::F7Blocks,
                HeartRateFormat::E6PerMinute,
                HeartRateFormat::F7PerMinute
            ]
        );
    }

    #[test]
    fn requests_each_format_with_its_command_and_sub_command() {
        let since = LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 0,
            minute: 0,
            second: 0,
        };
        let requests: Vec<Vec<u8>> = [
            FeatureBits::default(),
            FeatureBits::with(&[F7_HEART_RATE]),
            FeatureBits::with(&[PER_MINUTE_VITALS]),
            FeatureBits::with(&[F7_HEART_RATE, PER_MINUTE_VITALS]),
        ]
        .iter()
        .map(|features| heart_rate_history_request(features, since).bytes)
        .collect();

        assert_eq!(
            requests,
            vec![
                vec![0xE6, 0xFA],
                vec![0xF7, 0xFA],
                vec![0xE6, 0xEA],
                vec![0xF7, 0xEA]
            ]
        );
    }

    #[test]
    fn collects_e6_readings_until_e6_fd() {
        let mut sync = HeartRateRecordSync::default();
        sync.push(&[0xE6, 0x07, 0xEA, 0x0B, 0x1D, 0x08, 0x1E, 0x48])
            .unwrap();

        assert_eq!(
            sync.push(&[0xE6, 0xFD]),
            Ok(Some(vec![HeartRateRecord {
                date: NOVEMBER_29_2026,
                sample: HeartRateSample {
                    starts_at: MinuteOfDay(510),
                    bpm: 72
                }
            }]))
        );
    }

    #[test]
    fn ends_the_e6_sync_on_an_end_frame_with_a_trailing_byte() {
        let mut sync = HeartRateRecordSync::default();

        assert_eq!(sync.push(&[0xE6, 0xFD, 0x00]), Ok(Some(Vec::new())));
    }

    #[test]
    fn ends_the_f7_sync_on_an_end_frame_with_a_trailing_byte() {
        let mut sync = HeartRateBlockSync::new(&FeatureBits::with(&[FIVE_MINUTE_VITAL_BLOCKS]));

        assert_eq!(sync.push(&[0xF7, 0xFD, 0x00]), Ok(Some(Vec::new())));
    }

    #[test]
    fn keeps_e6_readings_from_41_to_199_bpm() {
        let mut sync = HeartRateRecordSync::default();
        for bpm in [40, 41, 199, 200] {
            sync.push(&[0xE6, 0x07, 0xEA, 0x0B, 0x1D, 0x08, 0x1E, bpm])
                .unwrap();
        }
        let records = sync.push(&[0xE6, 0xFD]).unwrap().unwrap();

        assert_eq!(
            records
                .iter()
                .map(|record| record.sample.bpm)
                .collect::<Vec<_>>(),
            vec![41, 199]
        );
    }

    #[test]
    fn reads_an_f7_block_of_twelve_readings_ending_at_its_hour() {
        let mut sync = HeartRateBlockSync::new(&FeatureBits::with(&[FIVE_MINUTE_VITAL_BLOCKS]));
        sync.push(&[
            0xF7, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x46, 0x00, 0x48, 0x28, 0xC8, 0xC7, 0x29, 0x50,
            0x51, 0x52, 0x53, 0x54,
        ])
        .unwrap();

        assert_eq!(
            sync.push(&[0xF7, 0xFD]),
            Ok(Some(vec![HeartRateBlock {
                end: BlockEnd {
                    date: NOVEMBER_29_2026,
                    hour: 10
                },
                step: BlockStep::FiveMinutes,
                bpm: vec![
                    Some(70),
                    None,
                    Some(72),
                    None,
                    None,
                    Some(199),
                    Some(41),
                    Some(80),
                    Some(81),
                    Some(82),
                    Some(83),
                    Some(84)
                ],
            }]))
        );
    }

    #[test]
    fn steps_f7_blocks_ten_minutes_without_the_five_minute_bit() {
        let mut sync = HeartRateBlockSync::new(&FeatureBits::default());
        sync.push(&[
            0xF7, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 70, 70, 70, 70, 70, 70, 70, 70, 70, 70, 70, 70,
        ])
        .unwrap();
        let blocks = sync.push(&[0xF7, 0xFD]).unwrap().unwrap();

        assert_eq!(blocks[0].step, BlockStep::TenMinutes);
    }

    #[test]
    fn leaves_a_9_byte_resting_rate_out_of_the_block_sync() {
        let resting = [0xF7, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x00, 0x3C, 0x00];

        assert_eq!(
            HeartRateBlockSync::new(&FeatureBits::default()).push(&resting),
            Err(Error::UnexpectedFrame {
                frame: resting.to_vec()
            })
        );
    }

    #[test]
    fn leaves_a_frame_of_another_length_out_of_the_e6_sync() {
        assert_eq!(
            HeartRateRecordSync::default().push(&[0xE6, 0x11]),
            Err(Error::UnexpectedFrame {
                frame: vec![0xE6, 0x11]
            })
        );
    }

    #[test]
    fn turns_block_readings_into_heart_rate_samples_one_step_long() {
        let mut bpm = vec![None; 11];
        bpm.push(Some(80));
        let block = HeartRateBlock {
            end: BlockEnd {
                date: NOVEMBER_29_2026,
                hour: 10,
            },
            step: BlockStep::TenMinutes,
            bpm,
        };

        assert_eq!(
            heart_rate_block_samples(&[block], UtcOffset { minutes: 330 }),
            Ok(vec![Sample {
                start: crate::time::UnixSeconds(1_795_926_600),
                end: crate::time::UnixSeconds(1_795_927_200),
                measurement: Measurement::HeartRate { bpm: 80 },
            }])
        );
    }
}
