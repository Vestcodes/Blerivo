use std::ops::{Range, RangeInclusive};

use super::Error;
use crate::protobuf::{Field, decode_fields, find_all_bytes, find_bytes};
use crate::readings::SleepStage;
use crate::ryeex_family::{
    HeartRate, Reading, Readings, Series, Sleep, SleepDurations, SleepSegment, Stress, Summary,
    Temperature, int32s, number, numbers, text,
};
use crate::time::{LocalDate, UnixSeconds};

const DATA_FIELD: u32 = 1;
const STEP_FIELD: u32 = 2;
const CALORIE_FIELD: u32 = 3;
const DISTANCE_FIELD: u32 = 4;
const HEART_RATE_FIELD: u32 = 5;
const BLOOD_OXYGEN_FIELD: u32 = 6;
const STRESS_FIELD: u32 = 7;
const SLEEP_FIELD: u32 = 9;
const TEMPERATURE_FIELD: u32 = 10;
const TIMEZONE_FIELD: u32 = 1;
const DATE_FIELD: u32 = 3;
const INTERVAL_FIELD: u32 = 4;
const SERIES_TOTAL_FIELD: u32 = 5;
const SERIES_ITEMS_FIELD: u32 = 6;
const MAX_FIELD: u32 = 5;
const MIN_FIELD: u32 = 6;
const AVG_FIELD: u32 = 7;
const READINGS_FIELD: u32 = 8;
const READING_OFFSET_FIELD: u32 = 1;
const READING_VALUE_FIELD: u32 = 2;
const READING_TYPE_FIELD: u32 = 3;
const REST_RATE_FIELD: u32 = 9;
const REST_OFFSET_FIELD: u32 = 10;
const LEVEL_RATIO_FIELD: u32 = 9;
const SLEEP_START_FIELD: u32 = 4;
const SLEEP_END_FIELD: u32 = 5;
const SLEEP_TOTAL_FIELD: u32 = 6;
const SLEEP_DEEP_FIELD: u32 = 7;
const SLEEP_LIGHT_FIELD: u32 = 8;
const SLEEP_WAKE_FIELD: u32 = 9;
const SLEEP_EYE_FIELD: u32 = 10;
const SLEEP_SEGMENTS_FIELD: u32 = 11;
const SEGMENT_DURATION_FIELD: u32 = 1;
const SEGMENT_STATE_FIELD: u32 = 2;
const DATE_LENGTH: usize = 8;
const YEAR_DIGITS: Range<usize> = 0..4;
const MONTH_DIGITS: Range<usize> = 4..6;
const DAY_DIGITS: Range<usize> = 6..8;
const MONTHS: RangeInclusive<u8> = 1..=12;
const DAYS: RangeInclusive<u8> = 1..=31;

/// One Data of a HealthResults; `date` is the local day its items belong to, read in the phone's zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthRecord {
    pub zone_id: String,
    pub date: LocalDate,
    pub data: HealthData,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthData {
    Steps(Series),
    /// In cal, 1000 to a kcal; the facts do not say whether active or total energy.
    Calories(Series),
    /// In metres.
    Distance(Series),
    HeartRate(HeartRate),
    BloodOxygen(Readings),
    Stress(Stress),
    Sleep(Sleep),
    /// NoiseFit drops it; the scale is not stated.
    Temperature(Temperature),
}

type PayloadDecoder = fn(&[Field<'_>]) -> Result<HealthData, Error>;

const PAYLOAD_DECODERS: [(u32, PayloadDecoder); 8] = [
    (STEP_FIELD, |fields| {
        decode_series(fields).map(HealthData::Steps)
    }),
    (CALORIE_FIELD, |fields| {
        decode_series(fields).map(HealthData::Calories)
    }),
    (DISTANCE_FIELD, |fields| {
        decode_series(fields).map(HealthData::Distance)
    }),
    (HEART_RATE_FIELD, |fields| {
        decode_heart_rate(fields).map(HealthData::HeartRate)
    }),
    (BLOOD_OXYGEN_FIELD, |fields| {
        decode_readings(fields).map(HealthData::BloodOxygen)
    }),
    (STRESS_FIELD, |fields| {
        decode_stress(fields).map(HealthData::Stress)
    }),
    (SLEEP_FIELD, |fields| {
        decode_sleep(fields).map(HealthData::Sleep)
    }),
    (TEMPERATURE_FIELD, |fields| {
        decode_temperature(fields).map(HealthData::Temperature)
    }),
];

/// The value of a DEV_RESULT_HEALTH_DATA response; a Data member the facts do not document is skipped.
pub fn decode_health_results(value: &[u8]) -> Result<Vec<HealthRecord>, Error> {
    let fields = decode_fields(value)?;
    find_all_bytes(&fields, DATA_FIELD)
        .into_iter()
        .filter_map(|data| decode_record(data).transpose())
        .collect()
}

/// Data is a oneof, so the first documented member present is the one.
fn decode_record(bytes: &[u8]) -> Result<Option<HealthRecord>, Error> {
    let fields = decode_fields(bytes)?;
    let Some((member, decode)) = PAYLOAD_DECODERS
        .iter()
        .find_map(|&(number, decode)| find_bytes(&fields, number).map(|member| (member, decode)))
    else {
        return Ok(None);
    };
    let member = decode_fields(member)?;
    Ok(Some(HealthRecord {
        zone_id: text(&member, TIMEZONE_FIELD),
        date: parse_date(&text(&member, DATE_FIELD))?,
        data: decode(&member)?,
    }))
}

/// `yyyyMMdd`.
fn parse_date(text: &str) -> Result<LocalDate, Error> {
    let invalid = || Error::InvalidDate {
        text: text.to_string(),
    };
    if text.len() != DATE_LENGTH || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let date = LocalDate {
        year: text[YEAR_DIGITS].parse().map_err(|_| invalid())?,
        month: text[MONTH_DIGITS].parse().map_err(|_| invalid())?,
        day: text[DAY_DIGITS].parse().map_err(|_| invalid())?,
    };
    if MONTHS.contains(&date.month) && DAYS.contains(&date.day) {
        Ok(date)
    } else {
        Err(invalid())
    }
}

fn decode_series(fields: &[Field<'_>]) -> Result<Series, Error> {
    Ok(Series {
        interval_seconds: number(fields, INTERVAL_FIELD, "interval")?,
        total: number(fields, SERIES_TOTAL_FIELD, "total")?,
        items: numbers(fields, SERIES_ITEMS_FIELD, "items")?,
    })
}

fn decode_summary(fields: &[Field<'_>]) -> Result<Summary, Error> {
    Ok(Summary {
        interval_seconds: number(fields, INTERVAL_FIELD, "interval")?,
        max: number(fields, MAX_FIELD, "max")?,
        min: number(fields, MIN_FIELD, "min")?,
        avg: number(fields, AVG_FIELD, "avg")?,
    })
}

fn decode_readings(fields: &[Field<'_>]) -> Result<Readings, Error> {
    Ok(Readings {
        summary: decode_summary(fields)?,
        items: find_all_bytes(fields, READINGS_FIELD)
            .into_iter()
            .map(decode_reading)
            .collect::<Result<_, _>>()?,
    })
}

fn decode_reading(bytes: &[u8]) -> Result<Reading, Error> {
    let fields = decode_fields(bytes)?;
    Ok(Reading {
        offset_seconds: number(&fields, READING_OFFSET_FIELD, "offset")?,
        value: number(&fields, READING_VALUE_FIELD, "value")?,
        kind: number(&fields, READING_TYPE_FIELD, "type")?,
    })
}

fn decode_heart_rate(fields: &[Field<'_>]) -> Result<HeartRate, Error> {
    Ok(HeartRate {
        readings: decode_readings(fields)?,
        resting_bpm: number(fields, REST_RATE_FIELD, "rest_rate")?,
        resting_offset_seconds: number(fields, REST_OFFSET_FIELD, "rest_offset")?,
    })
}

fn decode_stress(fields: &[Field<'_>]) -> Result<Stress, Error> {
    Ok(Stress {
        readings: decode_readings(fields)?,
        level_ratios: numbers(fields, LEVEL_RATIO_FIELD, "level_ratio")?,
    })
}

fn decode_sleep(fields: &[Field<'_>]) -> Result<Sleep, Error> {
    Ok(Sleep {
        start: UnixSeconds(number(fields, SLEEP_START_FIELD, "start_time")?),
        end: UnixSeconds(number(fields, SLEEP_END_FIELD, "end_time")?),
        durations: SleepDurations {
            total_seconds: number(fields, SLEEP_TOTAL_FIELD, "total_duration")?,
            deep_seconds: number(fields, SLEEP_DEEP_FIELD, "deep_duration")?,
            light_seconds: number(fields, SLEEP_LIGHT_FIELD, "light_duration")?,
            awake_seconds: number(fields, SLEEP_WAKE_FIELD, "wake_duration")?,
            rem_seconds: number(fields, SLEEP_EYE_FIELD, "eye_duration")?,
        },
        segments: find_all_bytes(fields, SLEEP_SEGMENTS_FIELD)
            .into_iter()
            .map(decode_segment)
            .collect::<Result<_, _>>()?,
    })
}

fn decode_segment(bytes: &[u8]) -> Result<SleepSegment, Error> {
    let fields = decode_fields(bytes)?;
    Ok(SleepSegment {
        duration_seconds: number(&fields, SEGMENT_DURATION_FIELD, "duration")?,
        stage: sleep_stage(number(&fields, SEGMENT_STATE_FIELD, "state")?),
    })
}

/// 0 deep, 1 light, 2 awake and 3 eye movement, which the vendor app shows as REM.
fn sleep_stage(code: u8) -> SleepStage {
    match code {
        0 => SleepStage::Deep,
        1 => SleepStage::Light,
        2 => SleepStage::Awake,
        3 => SleepStage::Rem,
        other => SleepStage::Unknown(other),
    }
}

fn decode_temperature(fields: &[Field<'_>]) -> Result<Temperature, Error> {
    Ok(Temperature {
        summary: decode_summary(fields)?,
        items: int32s(fields, READINGS_FIELD, "items")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };
    const STEPS: &str =
        "0a2612240a0c417369612f4b6f6c6b6174611a08323032363131323920ac02289601300030643032";
    const UNKNOWN_MEMBER: &str = "0a1a42180a0c417369612f4b6f6c6b6174611a083230323631313239";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn only_data(value: &str) -> HealthData {
        decode_health_results(&hex(value)).unwrap().remove(0).data
    }

    fn reading(offset_seconds: u32, value: u32, kind: u32) -> Reading {
        Reading {
            offset_seconds,
            value,
            kind,
        }
    }

    fn summary(interval_seconds: u32, max: u32, min: u32, avg: u32) -> Summary {
        Summary {
            interval_seconds,
            max,
            min,
            avg,
        }
    }

    fn segment(duration_seconds: u32, stage: SleepStage) -> SleepSegment {
        SleepSegment {
            duration_seconds,
            stage,
        }
    }

    #[test]
    fn decodes_a_record_with_its_zone_and_date() {
        assert_eq!(
            decode_health_results(&hex(STEPS)),
            Ok(vec![HealthRecord {
                zone_id: "Asia/Kolkata".to_string(),
                date: NOVEMBER_29_2026,
                data: HealthData::Steps(Series {
                    interval_seconds: 300,
                    total: 150,
                    items: vec![0, 100, 50],
                }),
            }])
        );
    }

    #[test]
    fn decodes_packed_calorie_items() {
        assert_eq!(
            only_data(concat!(
                "0a291a270a0c417369612f4b6f6c6b6174611a08323032363131323920901c28c0a9073206e0d4",
                "03e0d403"
            )),
            HealthData::Calories(Series {
                interval_seconds: 3_600,
                total: 120_000,
                items: vec![60_000, 60_000],
            })
        );
    }

    #[test]
    fn decodes_distance_items() {
        assert_eq!(
            only_data(concat!(
                "0a2622240a0c417369612f4b6f6c6b6174611a08323032363131323920901c28b81730e80730d0",
                "0f"
            )),
            HealthData::Distance(Series {
                interval_seconds: 3_600,
                total: 3_000,
                items: vec![1_000, 2_000],
            })
        );
    }

    #[test]
    fn decodes_heart_rate_readings_and_the_resting_rate() {
        assert_eq!(
            only_data(concat!(
                "0a3c2a3a0a0c417369612f4b6f6c6b6174611a08323032363131323920ac022878303c384b4208",
                "0880e10110481801420808ace30110501800483a50c070"
            )),
            HealthData::HeartRate(HeartRate {
                readings: Readings {
                    summary: summary(300, 120, 60, 75),
                    items: vec![reading(28_800, 72, 1), reading(29_100, 80, 0)],
                },
                resting_bpm: 58,
                resting_offset_seconds: 14_400,
            })
        );
    }

    #[test]
    fn decodes_blood_oxygen_readings() {
        assert_eq!(
            only_data(concat!(
                "0a2c322a0a0c417369612f4b6f6c6b6174611a08323032363131323920901c2863305f38614207",
                "08901c10611801"
            )),
            HealthData::BloodOxygen(Readings {
                summary: summary(3_600, 99, 95, 97),
                items: vec![reading(3_600, 97, 1)],
            })
        );
    }

    #[test]
    fn decodes_stress_readings_and_level_ratios() {
        assert_eq!(
            only_data(concat!(
                "0a353a330a0c417369612f4b6f6c6b6174611a08323032363131323920880e283c301438284208",
                "08a0990210281801480a4814481e4828"
            )),
            HealthData::Stress(Stress {
                readings: Readings {
                    summary: summary(1_800, 60, 20, 40),
                    items: vec![reading(36_000, 40, 1)],
                },
                level_ratios: vec![10, 20, 30, 40],
            })
        );
    }

    #[test]
    fn decodes_sleep_durations_and_stages_counted_from_0() {
        assert_eq!(
            only_data(concat!(
                "0a514a4f0a0c417369612f4b6f6c6b6174611a08323032363131323920989facd80628c8f3acd8",
                "0630b05438901c40901c48880e50880e5a0508901c10015a0508901c10005a0508880e10035a05",
                "08880e1002"
            )),
            HealthData::Sleep(Sleep {
                start: UnixSeconds(1_795_887_000),
                end: UnixSeconds(1_795_897_800),
                durations: SleepDurations {
                    total_seconds: 10_800,
                    deep_seconds: 3_600,
                    light_seconds: 3_600,
                    awake_seconds: 1_800,
                    rem_seconds: 1_800,
                },
                segments: vec![
                    segment(3_600, SleepStage::Light),
                    segment(3_600, SleepStage::Deep),
                    segment(1_800, SleepStage::Rem),
                    segment(1_800, SleepStage::Awake),
                ],
            })
        );
    }

    #[test]
    fn keeps_an_undocumented_sleep_state() {
        let HealthData::Sleep(sleep) =
            only_data("0a204a1e0a0c417369612f4b6f6c6b6174611a0832303236313132395a04083c1009")
        else {
            unreachable!()
        };

        assert_eq!(sleep.segments, vec![segment(60, SleepStage::Unknown(9))]);
    }

    #[test]
    fn rejects_a_sleep_state_beyond_a_byte() {
        assert_eq!(
            decode_health_results(&hex(
                "0a214a1f0a0c417369612f4b6f6c6b6174611a0832303236313132395a05083c10ac02"
            )),
            Err(Error::ValueOutOfRange {
                field: "state",
                value: 300
            })
        );
    }

    #[test]
    fn keeps_raw_temperature_items() {
        assert_eq!(
            only_data(concat!(
                "0a2752250a0c417369612f4b6f6c6b6174611a08323032363131323920d8042810300a380e400a",
                "4010"
            )),
            HealthData::Temperature(Temperature {
                summary: summary(600, 16, 10, 14),
                items: vec![10, 16],
            })
        );
    }

    #[test]
    fn keeps_a_negative_temperature_item() {
        assert_eq!(
            only_data(concat!(
                "0a3252300a0c417369612f4b6f6c6b6174611a08323032363131323920d8042810300a380e400a",
                "401040ecffffffffffffffff01"
            )),
            HealthData::Temperature(Temperature {
                summary: summary(600, 16, 10, 14),
                items: vec![10, 16, -20],
            })
        );
    }

    #[test]
    fn skips_an_undocumented_data_member() {
        let value = format!("{UNKNOWN_MEMBER}{STEPS}");

        assert_eq!(
            decode_health_results(&hex(&value)).map(|records| records.len()),
            Ok(1)
        );
    }

    #[test]
    fn rejects_a_date_with_separators() {
        assert_eq!(
            decode_health_results(&hex(
                "0a1c121a0a0c417369612f4b6f6c6b6174611a0a323032362d31312d3239"
            )),
            Err(Error::InvalidDate {
                text: "2026-11-29".to_string()
            })
        );
    }

    #[test]
    fn rejects_month_13() {
        assert_eq!(
            decode_health_results(&hex("0a0c120a1a083230323631333239")),
            Err(Error::InvalidDate {
                text: "20261329".to_string()
            })
        );
    }

    #[test]
    fn rejects_a_record_without_a_date() {
        assert_eq!(
            decode_health_results(&hex("0a05120320ac02")),
            Err(Error::InvalidDate {
                text: String::new()
            })
        );
    }
}
