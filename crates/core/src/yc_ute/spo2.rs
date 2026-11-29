use std::mem::take;

use super::features::{FIVE_MINUTE_VITAL_BLOCKS, PER_MINUTE_VITALS};
use super::frame::unexpected;
use super::history::{BlockEnd, BlockStep, XorCheck, block_samples, history_request};
use super::{Command, Error, FeatureBits};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDateTime, UtcOffset};

const SPO2: u8 = 0x34;
const BLOCKS: u8 = 0xFA;
const PER_MINUTE: u8 = 0xEA;
const END: u8 = 0xFD;
const BLOCK_LENGTH: usize = 20;
const BLOCK_END_OFFSET: usize = 2;
const PERCENT_OFFSET: usize = 8;
const ZERO_READING: u8 = 0x00;
const NO_READING: u8 = 0xFF;

/// The SpO2 history layout the feature bits pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spo2Format {
    /// 34 fa frames of twelve readings ending at an hour.
    Blocks,
    /// 34 ea packets of one reading per minute, read with `MinuteSync<Spo2Sample>`.
    PerMinute,
}

impl From<&FeatureBits> for Spo2Format {
    fn from(features: &FeatureBits) -> Self {
        if features.has(PER_MINUTE_VITALS) {
            Spo2Format::PerMinute
        } else {
            Spo2Format::Blocks
        }
    }
}

/// 34 fa on the main channel or 34 ea on the bulk one; the start keeps its hour and minute.
pub fn spo2_history_request(features: &FeatureBits, since: LocalDateTime) -> Command {
    match Spo2Format::from(features) {
        Spo2Format::Blocks => Command::main(history_request(features, &[SPO2, BLOCKS], since)),
        Spo2Format::PerMinute => {
            Command::bulk(history_request(features, &[SPO2, PER_MINUTE], since))
        }
    }
}

/// Twelve raw percentages, earliest first, the last stamped at `end`; the vendor SDK also clamps them to 70-100.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spo2Block {
    pub end: BlockEnd,
    pub step: BlockStep,
    pub percent: Vec<Option<u8>>,
}

/// Collects 34 fa blocks until 34 fa fd and checks the XOR it carries.
#[derive(Debug)]
pub struct Spo2BlockSync {
    step: BlockStep,
    check: XorCheck,
    blocks: Vec<Spo2Block>,
}

impl Spo2BlockSync {
    pub fn new(features: &FeatureBits) -> Self {
        Spo2BlockSync {
            step: BlockStep::five_minutes_with(features, FIVE_MINUTE_VITAL_BLOCKS),
            check: XorCheck::default(),
            blocks: Vec::new(),
        }
    }

    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<Spo2Block>>, Error> {
        match frame {
            [SPO2, BLOCKS, END, expected] => {
                self.check.verify(*expected)?;
                Ok(Some(take(&mut self.blocks)))
            }
            [SPO2, BLOCKS, ..] if frame.len() == BLOCK_LENGTH => {
                self.check.add(frame);
                self.blocks.push(Spo2Block {
                    end: BlockEnd::at(frame, BLOCK_END_OFFSET),
                    step: self.step,
                    percent: frame[PERCENT_OFFSET..]
                        .iter()
                        .map(|&value| present_percent(value))
                        .collect(),
                });
                Ok(None)
            }
            _ => Err(unexpected(frame)),
        }
    }
}

/// Raw percentages, one step long each.
pub fn spo2_block_samples(
    blocks: &[Spo2Block],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    blocks
        .iter()
        .map(|block| {
            let measurements = block
                .percent
                .iter()
                .map(|percent| percent.map(|percent| Measurement::OxygenSaturation { percent }));
            block_samples(block.end, block.step, measurements, offset)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|samples| samples.concat())
}

/// 0 and ff mean no reading.
pub(super) fn present_percent(value: u8) -> Option<u8> {
    match value {
        ZERO_READING | NO_READING => None,
        percent => Some(percent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::LocalDate;

    const BLOCK: [u8; 20] = [
        0x34, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x00, 0x61, 0x00, 0xFF, 0x5F, 0x3C, 0x65, 0x62,
        0x62, 0x63, 0x60, 0x61, 0x64,
    ];

    #[test]
    fn picks_per_minute_spo2_with_its_feature_bit() {
        let formats = [
            FeatureBits::default(),
            FeatureBits::with(&[PER_MINUTE_VITALS]),
        ]
        .map(|features| Spo2Format::from(&features));

        assert_eq!(formats, [Spo2Format::Blocks, Spo2Format::PerMinute]);
    }

    #[test]
    fn requests_blocks_on_the_main_channel_and_minutes_on_the_bulk_one() {
        let since = LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 0,
            minute: 0,
            second: 0,
        };
        let requests = [
            FeatureBits::default(),
            FeatureBits::with(&[PER_MINUTE_VITALS]),
        ]
        .map(|features| spo2_history_request(&features, since));

        assert_eq!(
            requests,
            [
                Command::main(vec![0x34, 0xFA]),
                Command::bulk(vec![0x34, 0xEA])
            ]
        );
    }

    #[test]
    fn reads_a_block_of_raw_percentages_without_0_or_ff() {
        let mut sync = Spo2BlockSync::new(&FeatureBits::with(&[FIVE_MINUTE_VITAL_BLOCKS]));
        sync.push(&BLOCK).unwrap();

        assert_eq!(
            sync.push(&[0x34, 0xFA, 0xFD, 0x6F]),
            Ok(Some(vec![Spo2Block {
                end: BlockEnd {
                    date: LocalDate {
                        year: 2026,
                        month: 11,
                        day: 29
                    },
                    hour: 10
                },
                step: BlockStep::FiveMinutes,
                percent: vec![
                    Some(97),
                    None,
                    None,
                    Some(95),
                    Some(60),
                    Some(101),
                    Some(98),
                    Some(98),
                    Some(99),
                    Some(96),
                    Some(97),
                    Some(100)
                ],
            }]))
        );
    }

    #[test]
    fn rejects_an_end_frame_whose_xor_does_not_match() {
        let mut sync = Spo2BlockSync::new(&FeatureBits::default());
        sync.push(&BLOCK).unwrap();

        assert_eq!(
            sync.push(&[0x34, 0xFA, 0xFD, 0x6E]),
            Err(Error::ChecksumMismatch {
                expected: 0x6E,
                actual: 0x6F
            })
        );
    }

    #[test]
    fn leaves_a_block_of_another_length_out() {
        assert_eq!(
            Spo2BlockSync::new(&FeatureBits::default()).push(&BLOCK[..19]),
            Err(Error::UnexpectedFrame {
                frame: BLOCK[..19].to_vec()
            })
        );
    }

    #[test]
    fn turns_block_readings_into_oxygen_saturation_samples() {
        let mut percent = vec![None; 11];
        percent.push(Some(97));
        let block = Spo2Block {
            end: BlockEnd {
                date: LocalDate {
                    year: 2026,
                    month: 11,
                    day: 29,
                },
                hour: 10,
            },
            step: BlockStep::TenMinutes,
            percent,
        };
        let samples = spo2_block_samples(&[block], UtcOffset { minutes: 330 }).unwrap();

        assert_eq!(
            samples[0].measurement,
            Measurement::OxygenSaturation { percent: 97 }
        );
    }
}
