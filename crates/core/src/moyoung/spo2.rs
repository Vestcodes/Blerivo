use std::ops::RangeInclusive;

use super::parts::{
    DayPart, MinuteRing, decode_byte_part, join_day_parts, part_request, split_minute_ring,
};
use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Sample, Spo2Sample, slot_samples};
use crate::time::{LocalDay, MinuteOfDay};

pub(super) const SPO2_COMMAND: u8 = 0x6B;
const TIMED_SPO2_COMMAND: u8 = 0x3C;
const SPO2_RING_COMMAND: u8 = 0x3E;
const SET_TIMING_SPO2_COMMAND: u8 = 0x7E;
const MEASURE_STATE_COMMAND: u8 = 0x8E;
const START_MEASUREMENT: u8 = 0x00;
const STOP_MEASUREMENT: u8 = 0xFF;
const LAST_PART_INDEX: u8 = 7;
const LAST_RING_PART_INDEX: u8 = 19;
const SLOT_MINUTES: u16 = 5;
pub(super) const VALID_PERCENT: RangeInclusive<u8> = 90..=100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Reading {
    pub percent: u8,
}

pub fn spo2_measurement_start() -> Vec<u8> {
    spo2_command(START_MEASUREMENT)
}

pub fn spo2_measurement_stop() -> Vec<u8> {
    spo2_command(STOP_MEASUREMENT)
}

fn spo2_command(action: u8) -> Vec<u8> {
    encode_frame(SPO2_COMMAND, &[action]).expect("a one-byte payload always fits a frame")
}

pub fn decode_spo2_result(payload: &[u8]) -> Result<Spo2Reading, Error> {
    let &percent = payload.first().ok_or(Error::EmptyPayload)?;
    Ok(Spo2Reading { percent })
}

/// Parts 0 to 3 cover today's scheduled 5-minute SpO2 and 4 to 7 yesterday's.
pub fn timed_spo2_request(index: u8) -> Result<Vec<u8>, Error> {
    part_request(TIMED_SPO2_COMMAND, index, LAST_PART_INDEX)
}

/// Part 0 to 19 of the last 24 hours of 1-minute SpO2; the vendor app never asks for it.
pub fn spo2_ring_request(index: u8) -> Result<Vec<u8>, Error> {
    part_request(SPO2_RING_COMMAND, index, LAST_RING_PART_INDEX)
}

/// A part of the 0x3C scheduled or 0x3E 24-hour SpO2; values outside 90-100 % are slots without a reading.
pub fn decode_spo2_part(payload: &[u8]) -> Result<DayPart<Option<u8>>, Error> {
    decode_byte_part(payload, VALID_PERCENT)
}

/// Joins one day's scheduled parts from midnight in index order, one slot every five minutes.
pub fn day_spo2(parts: &[DayPart<Option<u8>>]) -> Vec<Spo2Sample> {
    join_day_parts(parts, SLOT_MINUTES)
        .into_iter()
        .filter_map(|(starts_at, percent)| percent.map(|percent| spo2_sample(starts_at, percent)))
        .collect()
}

pub fn day_spo2_samples(
    day: LocalDay,
    parts: &[DayPart<Option<u8>>],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    slot_samples(day, &day_spo2(parts), SLOT_MINUTES)
}

/// Splits the joined 24-hour parts at the current local minute `now`.
pub fn ring_spo2(parts: &[DayPart<Option<u8>>], now: MinuteOfDay) -> MinuteRing<Spo2Sample> {
    split_minute_ring(parts, now, spo2_sample)
}

fn spo2_sample(starts_at: MinuteOfDay, percent: u8) -> Spo2Sample {
    Spo2Sample { starts_at, percent }
}

/// `interval_code` 0 switches scheduled SpO2 off and the vendor app sends 6 to switch it on; its unit is not stated.
pub fn set_timing_spo2_command(interval_code: u8) -> Vec<u8> {
    encode_frame(SET_TIMING_SPO2_COMMAND, &[interval_code])
        .expect("a one-byte payload always fits a frame")
}

/// Answered on 0x8E with the one-byte interval code.
pub fn timing_spo2_setting_request() -> Vec<u8> {
    encode_frame(MEASURE_STATE_COMMAND, &[]).expect("an empty payload always fits a frame")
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
    fn starts_a_measurement_with_action_00() {
        assert_eq!(
            spo2_measurement_start(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x6B, 0x00]
        );
    }

    #[test]
    fn stops_a_measurement_with_action_ff() {
        assert_eq!(
            spo2_measurement_stop(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x6B, 0xFF]
        );
    }

    #[test]
    fn decodes_the_percentage_from_the_first_byte() {
        assert_eq!(decode_spo2_result(&[97]), Ok(Spo2Reading { percent: 97 }));
    }

    #[test]
    fn rejects_an_empty_result() {
        assert_eq!(decode_spo2_result(&[]), Err(Error::EmptyPayload));
    }

    #[test]
    fn requests_yesterdays_first_spo2_part_with_command_0x3c() {
        assert_eq!(
            timed_spo2_request(4),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x3C, 0x04])
        );
    }

    #[test]
    fn rejects_a_scheduled_part_beyond_yesterday() {
        assert_eq!(
            timed_spo2_request(8),
            Err(Error::InvalidPartIndex { index: 8 })
        );
    }

    #[test]
    fn requests_the_last_ring_part_with_command_0x3e() {
        assert_eq!(
            spo2_ring_request(19),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x3E, 0x13])
        );
    }

    #[test]
    fn rejects_a_ring_part_beyond_the_twentieth() {
        assert_eq!(
            spo2_ring_request(20),
            Err(Error::InvalidPartIndex { index: 20 })
        );
    }

    #[test]
    fn keeps_readings_from_90_to_100_percent_and_drops_the_rest() {
        let part = decode_spo2_part(&[0x00, 89, 90, 100, 101]);

        assert_eq!(
            part.map(|part| part.values),
            Ok(vec![None, Some(90), Some(100), None])
        );
    }

    #[test]
    fn anchors_scheduled_spo2_for_five_minutes_from_midnight() {
        let parts = [DayPart {
            index: 0,
            values: vec![None, Some(97)],
        }];

        assert_eq!(
            day_spo2_samples(NOVEMBER_29_2026_IN_INDIA, &parts),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_890_900),
                end: UnixSeconds(1_795_891_200),
                measurement: Measurement::OxygenSaturation { percent: 97 },
            }])
        );
    }

    #[test]
    fn splits_the_spo2_ring_at_the_current_minute() {
        let parts = [DayPart {
            index: 0,
            values: vec![Some(96), Some(97)],
        }];

        assert_eq!(
            ring_spo2(&parts, MinuteOfDay(1)),
            MinuteRing {
                today: vec![Spo2Sample {
                    starts_at: MinuteOfDay(0),
                    percent: 96
                }],
                yesterday: vec![Spo2Sample {
                    starts_at: MinuteOfDay(1),
                    percent: 97
                }]
            }
        );
    }

    #[test]
    fn sets_the_scheduled_spo2_interval_code() {
        assert_eq!(
            set_timing_spo2_command(6),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x7E, 0x06]
        );
    }

    #[test]
    fn asks_the_scheduled_spo2_interval_with_an_empty_0x8e() {
        assert_eq!(
            timing_spo2_setting_request(),
            vec![0xFE, 0xEA, 0x10, 0x05, 0x8E]
        );
    }
}
