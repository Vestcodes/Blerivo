use std::ops::RangeInclusive;

use super::parts::{DayPart, MinuteRing, decode_byte_part, join_day_parts, split_minute_ring};
use super::{Error, encode_frame};
use crate::readings::{HeartRateSample, InstantOutOfRange, Sample, slot_samples};
use crate::time::{LocalDay, MinuteOfDay};

const TIMED_HEART_RATE_COMMAND: u8 = 0x35;
const HEART_RATE_RING_COMMAND: u8 = 0x36;
const SET_TIMING_HEART_RATE_COMMAND: u8 = 0x1F;
const TIMING_HEART_RATE_SETTING_COMMAND: u8 = 0x2F;
const LAST_PART_INDEX: u8 = 7;
const LAST_RING_PART_INDEX: u8 = 19;
const SLOT_MINUTES: u16 = 5;
pub(super) const VALID_BPM: RangeInclusive<u8> = 40..=200;

/// Parts 0 to 3 cover today and 4 to 7 yesterday.
pub fn timed_heart_rate_request(index: u8) -> Result<Vec<u8>, Error> {
    if index > LAST_PART_INDEX {
        return Err(Error::InvalidPartIndex { index });
    }
    encode_frame(TIMED_HEART_RATE_COMMAND, &[index])
}

/// A part of the 0x35 scheduled or 0x36 24-hour heart rates; `None` marks a slot without a reading.
pub fn decode_timed_heart_rate(payload: &[u8]) -> Result<DayPart<Option<u8>>, Error> {
    decode_byte_part(payload, VALID_BPM)
}

/// Joins one day's parts from midnight in index order, one slot every five minutes.
pub fn day_heart_rates(parts: &[DayPart<Option<u8>>]) -> Vec<HeartRateSample> {
    join_day_parts(parts, SLOT_MINUTES)
        .into_iter()
        .filter_map(|(starts_at, bpm)| bpm.map(|bpm| heart_rate_sample(starts_at, bpm)))
        .collect()
}

pub fn day_heart_rate_samples(
    day: LocalDay,
    parts: &[DayPart<Option<u8>>],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    slot_samples(day, &day_heart_rates(parts), SLOT_MINUTES)
}

/// Part 0 to 19 of the last 24 hours of 1-minute heart rates.
pub fn heart_rate_ring_request(index: u8) -> Result<Vec<u8>, Error> {
    if index > LAST_RING_PART_INDEX {
        return Err(Error::InvalidPartIndex { index });
    }
    encode_frame(HEART_RATE_RING_COMMAND, &[index])
}

/// Splits the joined ring at the current local minute `now`.
pub fn ring_heart_rates(
    parts: &[DayPart<Option<u8>>],
    now: MinuteOfDay,
) -> MinuteRing<HeartRateSample> {
    split_minute_ring(parts, now, heart_rate_sample)
}

fn heart_rate_sample(starts_at: MinuteOfDay, bpm: u8) -> HeartRateSample {
    HeartRateSample { starts_at, bpm }
}

/// `interval_code` 0 switches scheduled heart rate off; the facts do not state the code's unit.
pub fn set_timing_heart_rate_command(interval_code: u8) -> Vec<u8> {
    encode_frame(SET_TIMING_HEART_RATE_COMMAND, &[interval_code])
        .expect("a one-byte payload always fits a frame")
}

pub fn timing_heart_rate_setting_request() -> Vec<u8> {
    encode_frame(TIMING_HEART_RATE_SETTING_COMMAND, &[])
        .expect("an empty payload always fits a frame")
}

/// The interval code the watch reports, as `set_timing_heart_rate_command` takes it.
pub fn decode_timing_heart_rate_setting(payload: &[u8]) -> Result<u8, Error> {
    payload.first().copied().ok_or(Error::EmptyPayload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::time::{LocalDate, UnixSeconds, UtcOffset};

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        offset: INDIA,
    };
    const NOVEMBER_28_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 28,
        },
        offset: INDIA,
    };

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

    #[test]
    fn anchors_each_scheduled_reading_for_five_minutes() {
        let parts = [DayPart {
            index: 0,
            values: vec![Some(70)],
        }];

        assert_eq!(
            day_heart_rate_samples(NOVEMBER_29_2026_IN_INDIA, &parts),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_890_600),
                end: UnixSeconds(1_795_890_900),
                measurement: Measurement::HeartRate { bpm: 70 },
            }])
        );
    }

    #[test]
    fn requests_the_last_ring_part_with_command_0x36() {
        assert_eq!(
            heart_rate_ring_request(19),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x36, 0x13])
        );
    }

    #[test]
    fn rejects_a_ring_part_beyond_the_twentieth() {
        assert_eq!(
            heart_rate_ring_request(20),
            Err(Error::InvalidPartIndex { index: 20 })
        );
    }

    #[test]
    fn anchors_ring_minutes_from_now_on_yesterday() {
        let parts = [DayPart {
            index: 0,
            values: vec![Some(60), None, Some(62)],
        }];
        let ring = ring_heart_rates(&parts, MinuteOfDay(2));

        assert_eq!(
            ring.samples(NOVEMBER_29_2026_IN_INDIA, NOVEMBER_28_2026_IN_INDIA),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_804_320),
                    end: UnixSeconds(1_795_804_380),
                    measurement: Measurement::HeartRate { bpm: 62 },
                },
                Sample {
                    start: UnixSeconds(1_795_890_600),
                    end: UnixSeconds(1_795_890_660),
                    measurement: Measurement::HeartRate { bpm: 60 },
                },
            ])
        );
    }

    #[test]
    fn sets_the_scheduled_heart_rate_interval_code() {
        assert_eq!(
            set_timing_heart_rate_command(2),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x1F, 0x02]
        );
    }

    #[test]
    fn builds_the_documented_timing_setting_query() {
        assert_eq!(
            timing_heart_rate_setting_request(),
            vec![0xFE, 0xEA, 0x10, 0x05, 0x2F]
        );
    }

    #[test]
    fn reads_the_interval_code_from_the_first_byte() {
        assert_eq!(decode_timing_heart_rate_setting(&[0x03]), Ok(3));
    }

    #[test]
    fn rejects_an_empty_timing_setting() {
        assert_eq!(
            decode_timing_heart_rate_setting(&[]),
            Err(Error::EmptyPayload)
        );
    }
}
