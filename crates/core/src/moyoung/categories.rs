use super::parts::{DayPart, decode_fixed_width_part, join_day_parts};
use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Sample, StepSample, slot_samples};
use crate::time::LocalDay;

const STEPS_CATEGORY_COMMAND: u8 = 0x59;
const DISTANCE_CATEGORY_COMMAND: u8 = 0x5D;
const CALORIES_CATEGORY_COMMAND: u8 = 0x5C;
const LAST_PART_INDEX: u8 = 3;
const SLOT_MINUTES: u16 = 30;

/// Half a day of 30-minute step counts: parts 0 and 1 cover today, 2 and 3 yesterday.
pub fn steps_category_request(index: u8) -> Result<Vec<u8>, Error> {
    category_request(STEPS_CATEGORY_COMMAND, index)
}

pub fn distance_category_request(index: u8) -> Result<Vec<u8>, Error> {
    category_request(DISTANCE_CATEGORY_COMMAND, index)
}

pub fn calories_category_request(index: u8) -> Result<Vec<u8>, Error> {
    category_request(CALORIES_CATEGORY_COMMAND, index)
}

fn category_request(command: u8, index: u8) -> Result<Vec<u8>, Error> {
    if index > LAST_PART_INDEX {
        return Err(Error::InvalidPartIndex { index });
    }
    encode_frame(command, &[index])
}

pub fn decode_steps_category(payload: &[u8]) -> Result<DayPart<u16>, Error> {
    decode_fixed_width_part(payload, u16::from_le_bytes)
}

/// Raw u32 values; the vendor SDK divides them by 100 and states no unit.
pub fn decode_distance_category(payload: &[u8]) -> Result<DayPart<u32>, Error> {
    decode_fixed_width_part(payload, u32::from_le_bytes)
}

/// Raw u32 values; the vendor SDK divides them by 10 000 and states no unit.
pub fn decode_calories_category(payload: &[u8]) -> Result<DayPart<u32>, Error> {
    decode_fixed_width_part(payload, u32::from_le_bytes)
}

/// Joins one day's two step parts from midnight, one slot every 30 minutes.
pub fn half_hour_steps(parts: &[DayPart<u16>]) -> Vec<StepSample> {
    join_day_parts(parts, SLOT_MINUTES)
        .into_iter()
        .map(|(starts_at, steps)| StepSample { starts_at, steps })
        .collect()
}

pub fn half_hour_step_samples(
    day: LocalDay,
    parts: &[DayPart<u16>],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    slot_samples(day, &half_hour_steps(parts), SLOT_MINUTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::time::{LocalDate, UnixSeconds, UtcOffset};

    const NOVEMBER_29_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        offset: UtcOffset { minutes: 330 },
    };

    #[test]
    fn requests_yesterdays_first_steps_part_with_command_0x59() {
        assert_eq!(
            steps_category_request(2),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x59, 0x02])
        );
    }

    #[test]
    fn requests_distance_with_command_0x5d() {
        assert_eq!(
            distance_category_request(0),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x5D, 0x00])
        );
    }

    #[test]
    fn requests_calories_with_command_0x5c() {
        assert_eq!(
            calories_category_request(1),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x5C, 0x01])
        );
    }

    #[test]
    fn rejects_a_part_beyond_yesterday() {
        assert_eq!(
            steps_category_request(4),
            Err(Error::InvalidPartIndex { index: 4 })
        );
    }

    #[test]
    fn reads_steps_as_u16_little_endian() {
        assert_eq!(
            decode_steps_category(&[0x00, 0x10, 0x27, 0x05, 0x00]),
            Ok(DayPart {
                index: 0,
                values: vec![10_000, 5]
            })
        );
    }

    #[test]
    fn keeps_raw_distance_as_u32_little_endian() {
        assert_eq!(
            decode_distance_category(&[0x01, 0x40, 0xE2, 0x01, 0x00]),
            Ok(DayPart {
                index: 1,
                values: vec![123_456]
            })
        );
    }

    #[test]
    fn keeps_raw_calories_as_u32_little_endian() {
        assert_eq!(
            decode_calories_category(&[0x01, 0x78, 0x0A, 0xE3, 0x05]),
            Ok(DayPart {
                index: 1,
                values: vec![98_765_432]
            })
        );
    }

    #[test]
    fn anchors_each_slot_for_30_minutes_on_the_day() {
        let parts = [DayPart {
            index: 0,
            values: vec![0, 0, 120],
        }];

        assert_eq!(
            half_hour_step_samples(NOVEMBER_29_2026_IN_INDIA, &parts).map(|samples| samples[2]),
            Ok(Sample {
                start: UnixSeconds(1_795_894_200),
                end: UnixSeconds(1_795_896_000),
                measurement: Measurement::StepCount(120),
            })
        );
    }
}
