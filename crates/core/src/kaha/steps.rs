use super::{Error, encode_frame};
use crate::time::MinuteOfDay;

const FITNESS_CLASS: u8 = 0x01;
const GET_TODAY_STEPS: u8 = 0x00;
const GET_FIVE_MINUTE_STEPS: u8 = 0x06;
const TODAY_STEPS_LENGTH: usize = 3;
const OLDEST_DAY_OFFSET: u8 = 6;
const LAST_HOUR: u8 = 23;
const SLOT_LENGTH: usize = 2;
const SLOT_MINUTES: u16 = 5;
const NO_DATA: u16 = 0xFFFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TodaySteps {
    pub steps: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepSample {
    pub starts_at: MinuteOfDay,
    pub steps: u16,
}

pub fn today_steps_request() -> Vec<u8> {
    encode_frame(FITNESS_CLASS, GET_TODAY_STEPS, &[0x00])
        .expect("a one-byte payload always fits a frame")
}

/// Byte 0 echoes the request; the count follows as u16 little-endian.
pub fn decode_today_steps(payload: &[u8]) -> Result<TodaySteps, Error> {
    let [_, low, high, ..] = payload else {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum: TODAY_STEPS_LENGTH,
        });
    };
    Ok(TodaySteps {
        steps: u16::from_le_bytes([*low, *high]),
    })
}

/// Steps per 5-minute slot for one day, `day_offset` days back (0 is today, 6 the oldest).
pub fn five_minute_steps_request(
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    if day_offset > OLDEST_DAY_OFFSET {
        return Err(Error::InvalidDayOffset { day_offset });
    }
    if start_hour > end_hour || end_hour > LAST_HOUR {
        return Err(Error::InvalidHourRange {
            start_hour,
            end_hour,
        });
    }
    encode_frame(
        FITNESS_CLASS,
        GET_FIVE_MINUTE_STEPS,
        &[day_offset, start_hour, end_hour],
    )
}

/// One u16 little-endian count per slot from `start_hour`; FF FF marks a slot without data.
pub fn decode_five_minute_steps(payload: &[u8], start_hour: u8) -> Result<Vec<StepSample>, Error> {
    if !payload.len().is_multiple_of(SLOT_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: SLOT_LENGTH,
        });
    }
    let first_minute = MinuteOfDay::at(u16::from(start_hour), 0).0;
    let (slots, _) = payload.as_chunks::<SLOT_LENGTH>();
    Ok(slots
        .iter()
        .zip((first_minute..).step_by(usize::from(SLOT_MINUTES)))
        .map(|(slot, minute)| (u16::from_le_bytes(*slot), minute))
        .filter(|(steps, _)| *steps != NO_DATA)
        .map(|(steps, minute)| StepSample {
            starts_at: MinuteOfDay(minute),
            steps,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_todays_steps_with_class_01_command_00() {
        assert_eq!(today_steps_request(), vec![0x01, 0x00, 0x05, 0x00, 0x00]);
    }

    #[test]
    fn decodes_todays_count_after_the_echo_byte() {
        assert_eq!(
            decode_today_steps(&[0x00, 0x10, 0x27, 0x00, 0x00]),
            Ok(TodaySteps { steps: 10_000 })
        );
    }

    #[test]
    fn rejects_a_today_reply_without_a_full_count() {
        assert_eq!(
            decode_today_steps(&[0x00, 0x10]),
            Err(Error::PayloadTooShort {
                length: 2,
                minimum: 3
            })
        );
    }

    #[test]
    fn requests_a_days_five_minute_steps_for_an_hour_range() {
        assert_eq!(
            five_minute_steps_request(1, 6, 23),
            Ok(vec![0x01, 0x06, 0x07, 0x00, 0x01, 0x06, 0x17])
        );
    }

    #[test]
    fn rejects_a_day_older_than_six_days() {
        assert_eq!(
            five_minute_steps_request(7, 0, 23),
            Err(Error::InvalidDayOffset { day_offset: 7 })
        );
    }

    #[test]
    fn rejects_a_start_hour_after_the_end_hour() {
        assert_eq!(
            five_minute_steps_request(0, 10, 9),
            Err(Error::InvalidHourRange {
                start_hour: 10,
                end_hour: 9
            })
        );
    }

    #[test]
    fn rejects_an_end_hour_past_23() {
        assert_eq!(
            five_minute_steps_request(0, 0, 24),
            Err(Error::InvalidHourRange {
                start_hour: 0,
                end_hour: 24
            })
        );
    }

    #[test]
    fn places_each_slot_five_minutes_apart_from_the_start_hour_and_skips_empty_ones() {
        let samples = decode_five_minute_steps(&[0x64, 0x00, 0xFF, 0xFF, 0x0A, 0x00], 6);

        assert_eq!(
            samples,
            Ok(vec![
                StepSample {
                    starts_at: MinuteOfDay(360),
                    steps: 100
                },
                StepSample {
                    starts_at: MinuteOfDay(370),
                    steps: 10
                },
            ])
        );
    }

    #[test]
    fn rejects_a_payload_that_splits_a_slot() {
        assert_eq!(
            decode_five_minute_steps(&[0x64, 0x00, 0x0A], 6),
            Err(Error::InvalidRecordLength {
                length: 3,
                record_length: 2
            })
        );
    }
}
