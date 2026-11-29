use std::ops::RangeInclusive;

use super::parts::{DayPart, decode_byte_part, join_day_parts};
use super::{Error, encode_frame};
use crate::readings::HeartRateSample;

const TIMED_HEART_RATE_COMMAND: u8 = 0x35;
const LAST_PART_INDEX: u8 = 7;
const SLOT_MINUTES: u16 = 5;
const VALID_BPM: RangeInclusive<u8> = 40..=200;

/// Parts 0 to 3 cover today and 4 to 7 yesterday.
pub fn timed_heart_rate_request(index: u8) -> Result<Vec<u8>, Error> {
    if index > LAST_PART_INDEX {
        return Err(Error::InvalidPartIndex { index });
    }
    encode_frame(TIMED_HEART_RATE_COMMAND, &[index])
}

/// One of the day's parts of scheduled 5-minute heart rates; `None` marks a slot without a reading.
pub fn decode_timed_heart_rate(payload: &[u8]) -> Result<DayPart<Option<u8>>, Error> {
    decode_byte_part(payload, VALID_BPM)
}

/// Joins one day's parts from midnight in index order, one slot every five minutes.
pub fn day_heart_rates(parts: &[DayPart<Option<u8>>]) -> Vec<HeartRateSample> {
    join_day_parts(parts, SLOT_MINUTES)
        .into_iter()
        .filter_map(|(starts_at, bpm)| bpm.map(|bpm| HeartRateSample { starts_at, bpm }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::MinuteOfDay;

    #[test]
    fn requests_a_part_with_command_0x35() {
        assert_eq!(
            timed_heart_rate_request(2),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x35, 0x02])
        );
    }

    #[test]
    fn rejects_a_part_index_beyond_yesterday() {
        assert_eq!(
            timed_heart_rate_request(8),
            Err(Error::InvalidPartIndex { index: 8 })
        );
    }

    #[test]
    fn keeps_readings_from_40_to_200_bpm_and_drops_the_rest() {
        let part = decode_timed_heart_rate(&[0x01, 72, 39, 201, 40, 200]);

        assert_eq!(
            part.map(|part| part.values),
            Ok(vec![Some(72), None, None, Some(40), Some(200)])
        );
    }

    #[test]
    fn joins_parts_in_index_order_at_five_minute_steps() {
        let parts = [
            DayPart {
                index: 1,
                values: vec![Some(80)],
            },
            DayPart {
                index: 0,
                values: vec![Some(70), None],
            },
        ];

        assert_eq!(
            day_heart_rates(&parts),
            vec![
                HeartRateSample {
                    starts_at: MinuteOfDay(0),
                    bpm: 70
                },
                HeartRateSample {
                    starts_at: MinuteOfDay(10),
                    bpm: 80
                },
            ]
        );
    }
}
