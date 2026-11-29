use std::mem::take;

use super::features::FIVE_MINUTE_STRESS_BLOCKS;
use super::frame::{require_length, unexpected};
use super::history::{BLOCK_SLOTS, BlockEnd, BlockStep, XorCheck, history_request};
use super::{Command, Error, FeatureBits};
use crate::time::LocalDateTime;

const STRESS: u8 = 0x44;
const RECORDS: u8 = 0xFA;
const END: u8 = 0xFD;
const BLOCK_END_OFFSET: usize = 2;
const TRIPLES_OFFSET: usize = 8;
const TRIPLE_LENGTH: usize = 3;
const EMPTY_TRIPLE: [u8; TRIPLE_LENGTH] = [0xFF; TRIPLE_LENGTH];

/// 44 fa; the start keeps its hour and minute.
pub fn stress_history_request(features: &FeatureBits, since: LocalDateTime) -> Command {
    Command::main(history_request(features, &[STRESS, RECORDS], since))
}

/// Mood, stress and fatigue on scales the vendor does not state; boAt shows only `stress`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressReading {
    pub mood: u8,
    pub stress: u8,
    pub fatigue: u8,
}

/// Up to twelve readings, earliest first, the twelfth stamped at `end`; `None` is an empty slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StressBlock {
    pub end: BlockEnd,
    pub step: BlockStep,
    pub readings: Vec<Option<StressReading>>,
}

/// Collects 44 fa blocks until 44 fa fd and checks the XOR it carries.
#[derive(Debug)]
pub struct StressSync {
    step: BlockStep,
    check: XorCheck,
    blocks: Vec<StressBlock>,
}

impl StressSync {
    pub fn new(features: &FeatureBits) -> Self {
        StressSync {
            step: BlockStep::five_minutes_with(features, FIVE_MINUTE_STRESS_BLOCKS),
            check: XorCheck::default(),
            blocks: Vec::new(),
        }
    }

    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<StressBlock>>, Error> {
        match frame {
            [STRESS, RECORDS, END, expected] => {
                self.check.verify(*expected)?;
                Ok(Some(take(&mut self.blocks)))
            }
            [STRESS, RECORDS, ..] => {
                let block = stress_block(frame, self.step)?;
                self.check.add(frame);
                self.blocks.push(block);
                Ok(None)
            }
            _ => Err(unexpected(frame)),
        }
    }
}

fn stress_block(frame: &[u8], step: BlockStep) -> Result<StressBlock, Error> {
    require_length(frame, TRIPLES_OFFSET)?;
    let triples = &frame[TRIPLES_OFFSET..];
    let (readings, rest) = triples.as_chunks::<TRIPLE_LENGTH>();
    if !rest.is_empty() {
        return Err(Error::InvalidRecordLength {
            length: triples.len(),
            record_length: TRIPLE_LENGTH,
        });
    }
    if readings.len() > BLOCK_SLOTS {
        return Err(Error::TooManyReadings {
            count: readings.len(),
            maximum: BLOCK_SLOTS,
        });
    }
    Ok(StressBlock {
        end: BlockEnd::at(frame, BLOCK_END_OFFSET),
        step,
        readings: readings.iter().map(stress_reading).collect(),
    })
}

fn stress_reading(triple: &[u8; TRIPLE_LENGTH]) -> Option<StressReading> {
    match *triple {
        EMPTY_TRIPLE => None,
        [mood, stress, fatigue] => Some(StressReading {
            mood,
            stress,
            fatigue,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::LocalDate;

    const BLOCK: [u8; 17] = [
        0x44, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x00, 0x0A, 0x14, 0x1E, 0xFF, 0xFF, 0xFF, 0x0B,
        0x15, 0x1F,
    ];
    const END_FRAME: [u8; 4] = [0x44, 0xFA, 0xFD, 0x0F];

    fn blocks(features: &FeatureBits) -> Vec<StressBlock> {
        let mut sync = StressSync::new(features);
        sync.push(&BLOCK).unwrap();
        sync.push(&END_FRAME).unwrap().unwrap()
    }

    #[test]
    fn requests_stress_with_44_fa() {
        let since = LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 0,
            minute: 0,
            second: 0,
        };

        assert_eq!(
            stress_history_request(&FeatureBits::default(), since),
            Command::main(vec![0x44, 0xFA])
        );
    }

    #[test]
    fn reads_mood_stress_and_fatigue_triples_ending_at_the_hour() {
        assert_eq!(
            blocks(&FeatureBits::default()),
            vec![StressBlock {
                end: BlockEnd {
                    date: LocalDate {
                        year: 2026,
                        month: 11,
                        day: 29
                    },
                    hour: 10
                },
                step: BlockStep::TenMinutes,
                readings: vec![
                    Some(StressReading {
                        mood: 10,
                        stress: 20,
                        fatigue: 30
                    }),
                    None,
                    Some(StressReading {
                        mood: 11,
                        stress: 21,
                        fatigue: 31
                    }),
                ],
            }]
        );
    }

    #[test]
    fn steps_stress_five_minutes_with_its_own_feature_bit() {
        let features = FeatureBits::with(&[FIVE_MINUTE_STRESS_BLOCKS]);

        assert_eq!(blocks(&features)[0].step, BlockStep::FiveMinutes);
    }

    #[test]
    fn rejects_an_end_frame_whose_xor_does_not_match() {
        let mut sync = StressSync::new(&FeatureBits::default());
        sync.push(&BLOCK).unwrap();

        assert_eq!(
            sync.push(&[0x44, 0xFA, 0xFD, 0x00]),
            Err(Error::ChecksumMismatch {
                expected: 0x00,
                actual: 0x0F
            })
        );
    }

    #[test]
    fn rejects_a_block_that_splits_a_triple() {
        assert_eq!(
            StressSync::new(&FeatureBits::default()).push(&BLOCK[..16]),
            Err(Error::InvalidRecordLength {
                length: 8,
                record_length: 3
            })
        );
    }

    #[test]
    fn rejects_more_than_twelve_triples() {
        let mut block = BLOCK[..8].to_vec();
        block.extend([0x01; 13 * 3]);

        assert_eq!(
            StressSync::new(&FeatureBits::default()).push(&block),
            Err(Error::TooManyReadings {
                count: 13,
                maximum: 12
            })
        );
    }

    #[test]
    fn rejects_a_block_shorter_than_its_header() {
        assert_eq!(
            StressSync::new(&FeatureBits::default()).push(&BLOCK[..7]),
            Err(Error::FrameTooShort {
                length: 7,
                minimum: 8
            })
        );
    }
}
