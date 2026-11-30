use std::ops::RangeInclusive;

use super::fields::{require_length, u16_le};
use super::parts::{DayPart, MinuteRing, decode_fixed_width_part, part_request, split_minute_ring};
use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Sample, SkinTemperatureSample, slot_samples};
use crate::time::{LocalDay, MinuteOfDay};

pub(super) const TEMPERATURE_COMMAND: u8 = 0x3B;
const TEMPERATURE_RING_COMMAND: u8 = 0x3F;
const RESULT: u8 = 0x00;
const MEASURE: u8 = 0x01;
const SET_TIMING: u8 = 0x02;
const TIMING_STATE: u8 = 0x03;
const TIMED_PART: u8 = 0x04;
const ON: u8 = 1;
const OFF: u8 = 0;
const MEASURING: u8 = 1;
const TIMING_ENABLED: u8 = 0x01;
const TIMING_NOT_AVAILABLE: u8 = 0xFF;
const RESULT_LENGTH: usize = 3;
const VALUE_OFFSET: usize = 1;
const STATE_LENGTH: usize = 2;
const LAST_TIMED_PART_INDEX: u8 = 3;
const LAST_RING_PART_INDEX: u8 = 19;
const VALID_DECI_CELSIUS: RangeInclusive<u16> = 300..=450;
const SLOT_MINUTES: u16 = 30;
const SLOTS_PER_HALF_DAY: usize = 24;
const HALF_DAY_MINUTES: u16 = 720;
const HALF_DAYS_PER_DAY: i16 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingTemperatureState {
    Enabled,
    NotAvailable,
    Disabled,
}

/// A 0x3B reply; temperatures are tenths of a degree Celsius at the wrist, `None` when outside 30-45 °C.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemperatureReply {
    Measured { deci_celsius: Option<u16> },
    Measuring(bool),
    TimingState(TimingTemperatureState),
    TimedPart(DayPart<Option<u16>>),
}

/// One half day of scheduled 30-minute temperatures, placed on the day `days_ago` days back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HalfDayTemperatures {
    pub days_ago: u8,
    pub readings: Vec<SkinTemperatureSample>,
}

impl HalfDayTemperatures {
    pub fn samples(&self, day: LocalDay) -> Result<Vec<Sample>, InstantOutOfRange> {
        slot_samples(day, &self.readings, SLOT_MINUTES)
    }
}

pub fn temperature_measurement_start() -> Vec<u8> {
    temperature_command(&[MEASURE, ON])
}

pub fn temperature_measurement_stop() -> Vec<u8> {
    temperature_command(&[MEASURE, OFF])
}

pub fn timing_temperature_on_command() -> Vec<u8> {
    temperature_command(&[SET_TIMING, ON])
}

pub fn timing_temperature_off_command() -> Vec<u8> {
    temperature_command(&[SET_TIMING, OFF])
}

pub fn timing_temperature_state_request() -> Vec<u8> {
    temperature_command(&[TIMING_STATE])
}

/// Half day `index` back from the current one: today starts at 0, yesterday at 2 after noon and at 1 before.
pub fn timed_temperature_request(index: u8) -> Result<Vec<u8>, Error> {
    if index > LAST_TIMED_PART_INDEX {
        return Err(Error::InvalidPartIndex { index });
    }
    Ok(temperature_command(&[TIMED_PART, index]))
}

fn temperature_command(payload: &[u8]) -> Vec<u8> {
    encode_frame(TEMPERATURE_COMMAND, payload).expect("a short payload always fits a frame")
}

pub fn decode_temperature_reply(payload: &[u8]) -> Result<TemperatureReply, Error> {
    let (&subcommand, values) = payload.split_first().ok_or(Error::EmptyPayload)?;
    match subcommand {
        RESULT => {
            require_length(payload, RESULT_LENGTH)?;
            let raw = u16_le(payload, VALUE_OFFSET);
            Ok(TemperatureReply::Measured {
                deci_celsius: valid_temperature(raw),
            })
        }
        MEASURE => Ok(TemperatureReply::Measuring(
            state_byte(payload)? == MEASURING,
        )),
        TIMING_STATE => Ok(TemperatureReply::TimingState(timing_state(state_byte(
            payload,
        )?))),
        TIMED_PART => Ok(TemperatureReply::TimedPart(decode_temperature_part(
            values,
        )?)),
        subcommand => Err(Error::UnexpectedSubcommand { subcommand }),
    }
}

fn state_byte(payload: &[u8]) -> Result<u8, Error> {
    require_length(payload, STATE_LENGTH)?;
    Ok(payload[VALUE_OFFSET])
}

fn timing_state(state: u8) -> TimingTemperatureState {
    match state {
        TIMING_ENABLED => TimingTemperatureState::Enabled,
        TIMING_NOT_AVAILABLE => TimingTemperatureState::NotAvailable,
        _ => TimingTemperatureState::Disabled,
    }
}

/// Today holds the current half day, plus this morning once past noon.
pub fn todays_half_days(now: MinuteOfDay) -> usize {
    1 + usize::from(now.0 >= HALF_DAY_MINUTES)
}

/// Index 0 is the current half day and each index one half day earlier; `now` tells morning from afternoon.
pub fn half_day_temperatures(part: &DayPart<Option<u16>>, now: MinuteOfDay) -> HalfDayTemperatures {
    let current_half = i16::from(now.0 >= HALF_DAY_MINUTES);
    let halves_from_today = current_half - i16::from(part.index);
    let days_ago = -halves_from_today.div_euclid(HALF_DAYS_PER_DAY);
    let first_minute = halves_from_today.rem_euclid(HALF_DAYS_PER_DAY) as u16 * HALF_DAY_MINUTES;
    let readings = part
        .values
        .iter()
        .take(SLOTS_PER_HALF_DAY)
        .zip((first_minute..).step_by(usize::from(SLOT_MINUTES)))
        .filter_map(|(deci_celsius, minute)| {
            deci_celsius.map(|deci_celsius| temperature_sample(MinuteOfDay(minute), deci_celsius))
        })
        .collect();
    HalfDayTemperatures {
        days_ago: days_ago as u8,
        readings,
    }
}

/// Part 0 to 19 of the last 24 hours of 1-minute temperatures; the vendor app never asks for it.
pub fn temperature_ring_request(index: u8) -> Result<Vec<u8>, Error> {
    part_request(TEMPERATURE_RING_COMMAND, index, LAST_RING_PART_INDEX)
}

pub fn decode_temperature_ring(payload: &[u8]) -> Result<DayPart<Option<u16>>, Error> {
    decode_temperature_part(payload)
}

/// Splits the joined 24-hour parts at the current local minute `now`.
pub fn ring_temperatures(
    parts: &[DayPart<Option<u16>>],
    now: MinuteOfDay,
) -> MinuteRing<SkinTemperatureSample> {
    split_minute_ring(parts, now, temperature_sample)
}

/// An index byte, then u16 LE tenths of a degree Celsius per slot.
fn decode_temperature_part(payload: &[u8]) -> Result<DayPart<Option<u16>>, Error> {
    decode_fixed_width_part(payload, |bytes| {
        valid_temperature(u16::from_le_bytes(bytes))
    })
}

fn valid_temperature(deci_celsius: u16) -> Option<u16> {
    VALID_DECI_CELSIUS
        .contains(&deci_celsius)
        .then_some(deci_celsius)
}

fn temperature_sample(starts_at: MinuteOfDay, deci_celsius: u16) -> SkinTemperatureSample {
    SkinTemperatureSample {
        starts_at,
        deci_celsius,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::time::{LocalDate, UnixSeconds, UtcOffset};

    const TWO_PM: MinuteOfDay = MinuteOfDay(840);
    const NINE_AM: MinuteOfDay = MinuteOfDay(540);

    fn part(index: u8) -> DayPart<Option<u16>> {
        DayPart {
            index,
            values: vec![Some(365), None, Some(366)],
        }
    }

    #[test]
    fn builds_the_documented_measurement_start() {
        assert_eq!(
            temperature_measurement_start(),
            vec![0xFE, 0xEA, 0x10, 0x07, 0x3B, 0x01, 0x01]
        );
    }

    #[test]
    fn stops_a_measurement_with_00() {
        assert_eq!(
            temperature_measurement_stop(),
            vec![0xFE, 0xEA, 0x10, 0x07, 0x3B, 0x01, 0x00]
        );
    }

    #[test]
    fn switches_scheduled_temperature_on_with_subcommand_2() {
        assert_eq!(
            timing_temperature_on_command(),
            vec![0xFE, 0xEA, 0x10, 0x07, 0x3B, 0x02, 0x01]
        );
    }

    #[test]
    fn switches_scheduled_temperature_off() {
        assert_eq!(
            timing_temperature_off_command(),
            vec![0xFE, 0xEA, 0x10, 0x07, 0x3B, 0x02, 0x00]
        );
    }

    #[test]
    fn builds_the_documented_timing_state_query() {
        assert_eq!(
            timing_temperature_state_request(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x3B, 0x03]
        );
    }

    #[test]
    fn requests_a_scheduled_half_day_with_subcommand_4() {
        assert_eq!(
            timed_temperature_request(3),
            Ok(vec![0xFE, 0xEA, 0x10, 0x07, 0x3B, 0x04, 0x03])
        );
    }

    #[test]
    fn rejects_a_half_day_before_yesterday() {
        assert_eq!(
            timed_temperature_request(4),
            Err(Error::InvalidPartIndex { index: 4 })
        );
    }

    #[test]
    fn reads_a_result_in_tenths_of_a_degree() {
        assert_eq!(
            decode_temperature_reply(&[0x00, 0x6D, 0x01]),
            Ok(TemperatureReply::Measured {
                deci_celsius: Some(365)
            })
        );
    }

    #[test]
    fn keeps_45_degrees_and_drops_anything_hotter() {
        let part = decode_temperature_ring(&[0x00, 0xC2, 0x01, 0xC3, 0x01]);

        assert_eq!(part.map(|part| part.values), Ok(vec![Some(450), None]));
    }

    #[test]
    fn keeps_30_degrees_and_drops_anything_colder() {
        let part = decode_temperature_ring(&[0x00, 0x2C, 0x01, 0x2B, 0x01]);

        assert_eq!(part.map(|part| part.values), Ok(vec![Some(300), None]));
    }

    #[test]
    fn rejects_a_result_without_its_temperature() {
        assert_eq!(
            decode_temperature_reply(&[0x00, 0x6D]),
            Err(Error::PayloadTooShort {
                length: 2,
                minimum: 3
            })
        );
    }

    #[test]
    fn reads_the_measuring_state() {
        assert_eq!(
            decode_temperature_reply(&[0x01, 0x01]),
            Ok(TemperatureReply::Measuring(true))
        );
    }

    #[test]
    fn reads_timing_state_1_as_enabled() {
        assert_eq!(
            decode_temperature_reply(&[0x03, 0x01]),
            Ok(TemperatureReply::TimingState(
                TimingTemperatureState::Enabled
            ))
        );
    }

    #[test]
    fn reads_timing_state_ff_as_not_available() {
        assert_eq!(
            decode_temperature_reply(&[0x03, 0xFF]),
            Ok(TemperatureReply::TimingState(
                TimingTemperatureState::NotAvailable
            ))
        );
    }

    #[test]
    fn reads_any_other_timing_state_as_disabled() {
        assert_eq!(
            decode_temperature_reply(&[0x03, 0x00]),
            Ok(TemperatureReply::TimingState(
                TimingTemperatureState::Disabled
            ))
        );
    }

    #[test]
    fn rejects_a_state_reply_without_its_state() {
        assert_eq!(
            decode_temperature_reply(&[0x03]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn reads_a_scheduled_part_after_the_subcommand() {
        assert_eq!(
            decode_temperature_reply(&[0x04, 0x01, 0x6D, 0x01]),
            Ok(TemperatureReply::TimedPart(DayPart {
                index: 1,
                values: vec![Some(365)]
            }))
        );
    }

    #[test]
    fn rejects_an_undocumented_temperature_subcommand() {
        assert_eq!(
            decode_temperature_reply(&[0x02, 0x01]),
            Err(Error::UnexpectedSubcommand { subcommand: 2 })
        );
    }

    #[test]
    fn rejects_an_empty_temperature_reply() {
        assert_eq!(decode_temperature_reply(&[]), Err(Error::EmptyPayload));
    }

    #[test]
    fn places_part_0_after_noon_on_this_afternoon() {
        let half_day = half_day_temperatures(&part(0), TWO_PM);

        assert_eq!(
            (half_day.days_ago, half_day.readings[1].starts_at),
            (0, MinuteOfDay(780))
        );
    }

    #[test]
    fn places_part_1_after_noon_on_this_morning() {
        let half_day = half_day_temperatures(&part(1), TWO_PM);

        assert_eq!(
            (half_day.days_ago, half_day.readings[0].starts_at),
            (0, MinuteOfDay(0))
        );
    }

    #[test]
    fn places_part_2_after_noon_on_yesterday_afternoon() {
        let half_day = half_day_temperatures(&part(2), TWO_PM);

        assert_eq!(
            (half_day.days_ago, half_day.readings[0].starts_at),
            (1, MinuteOfDay(720))
        );
    }

    #[test]
    fn places_part_1_before_noon_on_yesterday_afternoon() {
        let half_day = half_day_temperatures(&part(1), NINE_AM);

        assert_eq!(
            (half_day.days_ago, half_day.readings[0].starts_at),
            (1, MinuteOfDay(720))
        );
    }

    #[test]
    fn places_part_2_before_noon_on_yesterday_morning() {
        let half_day = half_day_temperatures(&part(2), NINE_AM);

        assert_eq!(
            (half_day.days_ago, half_day.readings[0].starts_at),
            (1, MinuteOfDay(0))
        );
    }

    #[test]
    fn holds_one_half_day_before_noon_and_two_after() {
        assert_eq!(
            (todays_half_days(NINE_AM), todays_half_days(TWO_PM)),
            (1, 2)
        );
    }

    #[test]
    fn keeps_only_24_slots_of_a_half_day() {
        let long_part = DayPart {
            index: 0,
            values: vec![Some(365); 25],
        };

        assert_eq!(
            half_day_temperatures(&long_part, NINE_AM).readings.len(),
            24
        );
    }

    #[test]
    fn anchors_a_half_day_slot_for_30_minutes() {
        let yesterday_in_india = LocalDay {
            date: LocalDate {
                year: 2026,
                month: 11,
                day: 28,
            },
            offset: UtcOffset { minutes: 330 },
        };
        let half_day = half_day_temperatures(&part(2), TWO_PM);

        assert_eq!(
            half_day
                .samples(yesterday_in_india)
                .map(|samples| samples[0]),
            Ok(Sample {
                start: UnixSeconds(1_795_847_400),
                end: UnixSeconds(1_795_849_200),
                measurement: Measurement::SkinTemperature { deci_celsius: 365 },
            })
        );
    }

    #[test]
    fn requests_a_temperature_ring_part_with_command_0x3f() {
        assert_eq!(
            temperature_ring_request(0),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x3F, 0x00])
        );
    }

    #[test]
    fn splits_the_temperature_ring_at_the_current_minute() {
        let ring = ring_temperatures(&[part(0)], MinuteOfDay(1));

        assert_eq!((ring.today.len(), ring.yesterday.len()), (1, 1));
    }
}
