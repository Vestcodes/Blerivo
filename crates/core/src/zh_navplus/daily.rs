use super::Error;
use super::clock::unpack_date;
use super::report::{value_head, value_range};
use crate::readings::{HeartRateSample, SleepStage, StepSample};
use crate::time::{LocalDate, MinuteOfDay};

const SLOTS_OFFSET: usize = 4;
const STEPS_SLOT_COUNT_MASK: u8 = 0x1F;
const STEPS_SLOT_LENGTH: usize = 2;
const MINUTES_PER_STEPS_SLOT: u16 = 60;
const SEGMENTS_OFFSET: usize = 3;
const SEGMENT_LENGTH: usize = 2;
const SEGMENT_HOUR_SHIFT: u16 = 11;
const SEGMENT_MINUTE_SHIFT: u16 = 5;
const SEGMENT_MINUTE_MASK: u16 = 0x3F;
const SEGMENT_STAGE_MASK: u16 = 0x0F;
const HEART_RATE_SLOT_COUNT: usize = 288;
const MINUTES_PER_HEART_RATE_SLOT: u16 = 5;
const NO_HEART_RATE: u8 = 0;

/// One day's steps per slot from midnight; the vendor app reads each slot as an hour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailySteps {
    pub date: LocalDate,
    pub slots: Vec<StepSample>,
}

/// One night; a start from 15:00 falls on `date` and an earlier one on the next day, as the vendor app places them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepNight {
    pub date: LocalDate,
    pub segments: Vec<SleepSegment>,
}

/// A stage that lasts until the next segment starts; the last start marks waking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSegment {
    pub starts_at: MinuteOfDay,
    pub stage: SleepStage,
}

/// Five-minute slots from midnight without the empty ones; the vendor discards a day with any 1 to 44 bpm slot,
/// which this keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateDay {
    pub date: LocalDate,
    pub readings: Vec<HeartRateSample>,
}

/// Byte 2 is not documented; byte 3 holds the slot count in its low five bits.
pub(super) fn decode_daily_steps(value: &[u8]) -> Result<DailySteps, Error> {
    let [date_high, date_low, _, slot_count] = value_head(value)?;
    let slot_count = usize::from(slot_count & STEPS_SLOT_COUNT_MASK);
    let slots = value_range(value, SLOTS_OFFSET, slot_count * STEPS_SLOT_LENGTH)?;
    let (slots, _) = slots.as_chunks::<STEPS_SLOT_LENGTH>();
    Ok(DailySteps {
        date: unpack_date(u16::from_be_bytes([date_high, date_low]))?,
        slots: slots
            .iter()
            .zip((0..).step_by(usize::from(MINUTES_PER_STEPS_SLOT)))
            .map(|(slot, minute)| StepSample {
                starts_at: MinuteOfDay(minute),
                steps: u16::from_be_bytes(*slot),
            })
            .collect(),
    })
}

pub(super) fn decode_sleep_night(value: &[u8]) -> Result<SleepNight, Error> {
    let [date_high, date_low, segment_count] = value_head(value)?;
    let segments = value_range(
        value,
        SEGMENTS_OFFSET,
        usize::from(segment_count) * SEGMENT_LENGTH,
    )?;
    let (segments, _) = segments.as_chunks::<SEGMENT_LENGTH>();
    Ok(SleepNight {
        date: unpack_date(u16::from_be_bytes([date_high, date_low]))?,
        segments: segments
            .iter()
            .map(|segment| sleep_segment(u16::from_be_bytes(*segment)))
            .collect(),
    })
}

/// Hour (5 bits), minute (6), an unused bit, then the stage (4).
fn sleep_segment(packed: u16) -> SleepSegment {
    SleepSegment {
        starts_at: MinuteOfDay::at(
            packed >> SEGMENT_HOUR_SHIFT,
            packed >> SEGMENT_MINUTE_SHIFT & SEGMENT_MINUTE_MASK,
        ),
        stage: sleep_stage((packed & SEGMENT_STAGE_MASK) as u8),
    }
}

/// Code 1 is not described by the vendor, which shows it as awake.
fn sleep_stage(code: u8) -> SleepStage {
    match code {
        2 => SleepStage::Light,
        3 => SleepStage::Deep,
        4 => SleepStage::Awake,
        6 => SleepStage::Rem,
        other => SleepStage::Unknown(other),
    }
}

/// Bytes 2 and 3 are not read by the vendor.
pub(super) fn decode_heart_rate_day(value: &[u8]) -> Result<HeartRateDay, Error> {
    let [date_high, date_low] = value_head(value)?;
    let slots = value_range(value, SLOTS_OFFSET, HEART_RATE_SLOT_COUNT)?;
    Ok(HeartRateDay {
        date: unpack_date(u16::from_be_bytes([date_high, date_low]))?,
        readings: slots
            .iter()
            .zip((0..).step_by(usize::from(MINUTES_PER_HEART_RATE_SLOT)))
            .filter(|(bpm, _)| **bpm != NO_HEART_RATE)
            .map(|(&bpm, minute)| HeartRateSample {
                starts_at: MinuteOfDay(minute),
                bpm,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_28_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 28,
    };

    fn steps(minute: u16, steps: u16) -> StepSample {
        StepSample {
            starts_at: MinuteOfDay(minute),
            steps,
        }
    }

    #[test]
    fn decodes_hourly_step_slots_from_the_masked_count() {
        let value = [0x35, 0x7C, 0x00, 0xE3, 0x00, 0x64, 0x00, 0x00, 0x00, 0xFA];

        assert_eq!(
            decode_daily_steps(&value),
            Ok(DailySteps {
                date: NOVEMBER_28_2026,
                slots: vec![steps(0, 100), steps(60, 0), steps(120, 250)],
            })
        );
    }

    #[test]
    fn rejects_steps_with_fewer_slots_than_counted() {
        let value = [0x35, 0x7C, 0x00, 0x03, 0x00, 0x64, 0x00, 0x00];

        assert_eq!(
            decode_daily_steps(&value),
            Err(Error::ValueTooShort {
                length: 8,
                minimum: 10
            })
        );
    }

    #[test]
    fn rejects_a_report_dated_before_2017() {
        let value = [0x20, 0x21, 0x00, 0x00];

        assert_eq!(
            decode_daily_steps(&value),
            Err(Error::InvalidDate {
                year: 2016,
                month: 1,
                day: 1
            })
        );
    }

    #[test]
    fn decodes_sleep_segments_ignoring_the_unused_bit() {
        let value = [0x35, 0x7C, 0x03, 0xBB, 0xD2, 0x11, 0xE3, 0x35, 0xA4];

        assert_eq!(
            decode_sleep_night(&value),
            Ok(SleepNight {
                date: NOVEMBER_28_2026,
                segments: vec![
                    SleepSegment {
                        starts_at: MinuteOfDay::at(23, 30),
                        stage: SleepStage::Light
                    },
                    SleepSegment {
                        starts_at: MinuteOfDay::at(2, 15),
                        stage: SleepStage::Deep
                    },
                    SleepSegment {
                        starts_at: MinuteOfDay::at(6, 45),
                        stage: SleepStage::Awake
                    },
                ],
            })
        );
    }

    #[test]
    fn rejects_a_night_with_fewer_segments_than_counted() {
        assert_eq!(
            decode_sleep_night(&[0x35, 0x7C, 0x02, 0xBB, 0xD2]),
            Err(Error::ValueTooShort {
                length: 5,
                minimum: 7
            })
        );
    }

    #[test]
    fn maps_every_documented_sleep_stage_code() {
        let stages: Vec<SleepStage> = [2, 3, 4, 6, 1].into_iter().map(sleep_stage).collect();

        assert_eq!(
            stages,
            vec![
                SleepStage::Light,
                SleepStage::Deep,
                SleepStage::Awake,
                SleepStage::Rem,
                SleepStage::Unknown(1)
            ]
        );
    }

    #[test]
    fn places_heart_rate_slots_five_minutes_apart_and_skips_empty_ones() {
        let mut value = vec![0x35, 0x7C, 0xFF, 0xFF, 72];
        value.extend([0; 286]);
        value.push(80);

        assert_eq!(
            decode_heart_rate_day(&value),
            Ok(HeartRateDay {
                date: NOVEMBER_28_2026,
                readings: vec![
                    HeartRateSample {
                        starts_at: MinuteOfDay(0),
                        bpm: 72
                    },
                    HeartRateSample {
                        starts_at: MinuteOfDay(1_435),
                        bpm: 80
                    },
                ],
            })
        );
    }

    #[test]
    fn rejects_a_heart_rate_day_short_of_288_slots() {
        assert_eq!(
            decode_heart_rate_day(&[0x35, 0x7C, 0x00, 0x00, 72]),
            Err(Error::ValueTooShort {
                length: 5,
                minimum: 292
            })
        );
    }
}
