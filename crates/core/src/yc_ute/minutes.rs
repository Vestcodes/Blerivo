use std::marker::PhantomData;
use std::mem::take;

use super::Error;
use super::frame::{DATE_LENGTH, date_at, require_length, unexpected};
use super::heart_rate::valid_bpm;
use super::history::XorCheck;
use super::spo2::present_percent;
use crate::readings::{
    HeartRateSample, InstantOutOfRange, Sample, SlotReading, Spo2Sample, slot_samples,
};
use crate::time::{LocalDate, LocalDay, MinuteOfDay, UtcOffset};

const HEART_RATE: u8 = 0xF7;
const SPO2: u8 = 0x34;
const PACKET: u8 = 0xEA;
const END: u8 = 0xED;
const DAY_INDEX_LOW_OFFSET: usize = 3;
const PACKET_INDEX_LOW_OFFSET: usize = 5;
const PAYLOAD_OFFSET: usize = 6;
const FIRST_INDEX: u8 = 0x01;
const MINUTE_SLOT: u16 = 1;

/// A per-minute reading and the command its packets arrive under.
pub trait MinuteReading: Sized {
    const COMMAND: u8;

    fn at_minute(starts_at: MinuteOfDay, value: u8) -> Option<Self>;
}

/// Drops 0, ff and anything outside 41 to 199 bpm, as the vendor does.
impl MinuteReading for HeartRateSample {
    const COMMAND: u8 = HEART_RATE;

    fn at_minute(starts_at: MinuteOfDay, value: u8) -> Option<Self> {
        valid_bpm(value).map(|bpm| HeartRateSample { starts_at, bpm })
    }
}

/// Drops 0 and ff, which mean no reading.
impl MinuteReading for Spo2Sample {
    const COMMAND: u8 = SPO2;

    fn at_minute(starts_at: MinuteOfDay, value: u8) -> Option<Self> {
        present_percent(value).map(|percent| Spo2Sample { starts_at, percent })
    }
}

/// One local day of readings, one per minute from 00:00.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinuteDay<R> {
    pub date: LocalDate,
    pub readings: Vec<R>,
}

/// Joins ea packets into day blocks (yyyy MM dd, then one byte per minute) and checks the XOR in the ed frame.
#[derive(Debug)]
pub struct MinuteSync<R> {
    check: XorCheck,
    days: Vec<Vec<u8>>,
    reading: PhantomData<R>,
}

impl<R: MinuteReading> Default for MinuteSync<R> {
    fn default() -> Self {
        MinuteSync {
            check: XorCheck::default(),
            days: Vec::new(),
            reading: PhantomData,
        }
    }
}

impl<R: MinuteReading> MinuteSync<R> {
    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<MinuteDay<R>>>, Error> {
        match frame {
            [command, PACKET, ..] if *command == R::COMMAND => {
                self.add_packet(frame)?;
                Ok(None)
            }
            [command, END, expected] if *command == R::COMMAND => {
                self.check.verify(*expected)?;
                take(&mut self.days)
                    .iter()
                    .map(|block| minute_day(block))
                    .collect::<Result<_, _>>()
                    .map(Some)
            }
            _ => Err(unexpected(frame)),
        }
    }

    /// Only the low bytes of the indexes are read: packet 01 opens a day, and opening day 01 starts a new list.
    fn add_packet(&mut self, frame: &[u8]) -> Result<(), Error> {
        require_length(frame, PAYLOAD_OFFSET)?;
        self.check.add(frame);
        if frame[PACKET_INDEX_LOW_OFFSET] == FIRST_INDEX {
            self.open_day(frame[DAY_INDEX_LOW_OFFSET]);
        }
        let day = self
            .days
            .last_mut()
            .ok_or(Error::ContinuationWithoutStart)?;
        day.extend_from_slice(&frame[PAYLOAD_OFFSET..]);
        Ok(())
    }

    fn open_day(&mut self, day_index_low: u8) {
        if day_index_low == FIRST_INDEX {
            self.days.clear();
        }
        self.days.push(Vec::new());
    }
}

/// Each reading covers its own minute.
pub fn minute_samples<R: SlotReading>(
    days: &[MinuteDay<R>],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    days.iter()
        .map(|day| {
            let local_day = LocalDay {
                date: day.date,
                offset,
            };
            slot_samples(local_day, &day.readings, MINUTE_SLOT)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|samples| samples.concat())
}

fn minute_day<R: MinuteReading>(block: &[u8]) -> Result<MinuteDay<R>, Error> {
    if block.len() < DATE_LENGTH {
        return Err(Error::DayBlockTooShort {
            length: block.len(),
        });
    }
    let readings = (0..)
        .zip(&block[DATE_LENGTH..])
        .filter_map(|(minute, &value)| R::at_minute(MinuteOfDay(minute), value))
        .collect();
    Ok(MinuteDay {
        date: date_at(block, 0),
        readings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST_PACKET: [u8; 14] = [
        0xF7, 0xEA, 0x00, 0x01, 0x00, 0x01, 0x07, 0xEA, 0x0B, 0x1D, 0x00, 0x48, 0xFF, 0x49,
    ];
    const SECOND_PACKET: [u8; 8] = [0xF7, 0xEA, 0x00, 0x01, 0x00, 0x02, 0x4A, 0x1E];

    fn heart_rate(minute: u16, bpm: u8) -> HeartRateSample {
        HeartRateSample {
            starts_at: MinuteOfDay(minute),
            bpm,
        }
    }

    #[test]
    fn joins_packets_into_a_day_of_valid_minutes() {
        let mut sync = MinuteSync::<HeartRateSample>::default();
        for packet in [&FIRST_PACKET[..], &SECOND_PACKET] {
            sync.push(packet).unwrap();
        }

        assert_eq!(
            sync.push(&[0xF7, 0xED, 0x52]),
            Ok(Some(vec![MinuteDay {
                date: LocalDate {
                    year: 2026,
                    month: 11,
                    day: 29
                },
                readings: vec![heart_rate(1, 72), heart_rate(3, 73), heart_rate(4, 74)],
            }]))
        );
    }

    #[test]
    fn starts_a_new_day_at_packet_01() {
        let mut sync = MinuteSync::<HeartRateSample>::default();
        let mut next_day = FIRST_PACKET;
        next_day[3] = 0x02;
        for packet in [FIRST_PACKET, next_day] {
            sync.push(&packet).unwrap();
        }
        let days = sync.push(&[0xF7, 0xED, 0x03]).unwrap().unwrap();

        assert_eq!(days.len(), 2);
    }

    #[test]
    fn starts_a_new_list_at_day_01() {
        let mut sync = MinuteSync::<HeartRateSample>::default();
        for _ in 0..2 {
            sync.push(&FIRST_PACKET).unwrap();
        }
        let days = sync.push(&[0xF7, 0xED, 0x00]).unwrap().unwrap();

        assert_eq!(days.len(), 1);
    }

    #[test]
    fn reads_spo2_minutes_from_34_packets_and_drops_0_and_ff() {
        let mut sync = MinuteSync::<Spo2Sample>::default();
        sync.push(&[
            0x34, 0xEA, 0x00, 0x01, 0x00, 0x01, 0x07, 0xEA, 0x0B, 0x1D, 0x00, 0x61, 0xFF, 0x60,
        ])
        .unwrap();
        let days = sync.push(&[0x34, 0xED, 0x05]).unwrap().unwrap();

        assert_eq!(
            days[0].readings,
            vec![
                Spo2Sample {
                    starts_at: MinuteOfDay(1),
                    percent: 97
                },
                Spo2Sample {
                    starts_at: MinuteOfDay(3),
                    percent: 96
                },
            ]
        );
    }

    #[test]
    fn rejects_an_end_frame_whose_xor_does_not_match() {
        let mut sync = MinuteSync::<HeartRateSample>::default();
        sync.push(&FIRST_PACKET).unwrap();

        assert_eq!(
            sync.push(&[0xF7, 0xED, 0x00]),
            Err(Error::ChecksumMismatch {
                expected: 0x00,
                actual: 0x05
            })
        );
    }

    #[test]
    fn rejects_a_continuation_before_any_day() {
        assert_eq!(
            MinuteSync::<HeartRateSample>::default().push(&SECOND_PACKET),
            Err(Error::ContinuationWithoutStart)
        );
    }

    #[test]
    fn rejects_a_day_block_without_a_full_date() {
        let mut sync = MinuteSync::<HeartRateSample>::default();
        sync.push(&[0xF7, 0xEA, 0x00, 0x01, 0x00, 0x01, 0x07, 0xEA])
            .unwrap();

        assert_eq!(
            sync.push(&[0xF7, 0xED, 0xED]),
            Err(Error::DayBlockTooShort { length: 2 })
        );
    }

    #[test]
    fn rejects_a_packet_shorter_than_its_indexes() {
        assert_eq!(
            MinuteSync::<HeartRateSample>::default().push(&[0xF7, 0xEA, 0x00]),
            Err(Error::FrameTooShort {
                length: 3,
                minimum: 6
            })
        );
    }

    #[test]
    fn leaves_spo2_packets_out_of_a_heart_rate_sync() {
        assert_eq!(
            MinuteSync::<HeartRateSample>::default().push(&[0x34, 0xED, 0x00]),
            Err(Error::UnexpectedFrame {
                frame: vec![0x34, 0xED, 0x00]
            })
        );
    }

    #[test]
    fn anchors_each_minute_on_its_local_day() {
        let day = MinuteDay {
            date: LocalDate {
                year: 2026,
                month: 11,
                day: 29,
            },
            readings: vec![heart_rate(1, 72)],
        };

        assert_eq!(
            minute_samples(&[day], UtcOffset { minutes: 330 }),
            Ok(vec![Sample {
                start: crate::time::UnixSeconds(1_795_890_660),
                end: crate::time::UnixSeconds(1_795_890_720),
                measurement: crate::readings::Measurement::HeartRate { bpm: 72 },
            }])
        );
    }
}
