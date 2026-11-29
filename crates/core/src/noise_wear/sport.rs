use super::clock::decode_time_zone;
use super::{Error, TimeZone};
use crate::protobuf::{Field, decode_fields, find_all_bytes, find_bytes, find_fixed32};
use crate::ryeex_family::{int32, number, numbers};
use crate::time::UnixSeconds;

const RECORD_FIELD: u32 = 1;
const ZONE_FIELD: u32 = 1;
const SESSION_ID_FIELD: u32 = 2;
const TYPE_FIELD: u32 = 3;
const START_FIELD: u32 = 4;
const END_FIELD: u32 = 5;
const DURATION_FIELD: u32 = 6;
const CALORIE_FIELD: u32 = 7;
const DISTANCE_FIELD: u32 = 8;
const STEP_FIELD: u32 = 9;
const STEP_FREQUENCY_FIELD: u32 = 10;
const STEP_STRIDES_FIELD: u32 = 11;
const MAX_HEART_RATE_FIELD: u32 = 12;
const MIN_HEART_RATE_FIELD: u32 = 13;
const AVG_HEART_RATE_FIELD: u32 = 14;
const HEART_RATE_SECTIONS_FIELD: u32 = 15;
const ITEM_INTERVAL_FIELD: u32 = 16;
const ITEMS_FIELD: u32 = 17;
const AVG_SPEED_FIELD: u32 = 18;
const AVG_PACE_FIELD: u32 = 19;
const PACE_KM_FIELD: u32 = 20;
const ITEM_HEART_RATE_FIELD: u32 = 1;
const ITEM_PACE_FIELD: u32 = 2;

/// One workout; `sport_type` is the vendor's code (1 outdoor run, 2 outdoor walk, ...).
#[derive(Debug, Clone, PartialEq)]
pub struct SportRecord {
    pub session_id: u32,
    pub sport_type: u32,
    pub zone: TimeZone,
    pub start: UnixSeconds,
    pub end: UnixSeconds,
    pub duration_seconds: u32,
    pub totals: SportTotals,
    pub heart_rate: SportHeartRate,
    pub pace: SportPace,
    pub curve: SportCurve,
}

/// Calories in cal (1000 to a kcal); distance in metres only by inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SportTotals {
    pub calories_cal: u32,
    pub distance_m: u32,
    pub steps: u32,
}

/// Six zone durations; the vendor app adds the first two as warm-up, then fat burn, aerobic, anaerobic, extreme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SportHeartRate {
    pub max_bpm: u32,
    pub min_bpm: u32,
    pub average_bpm: u32,
    pub zone_seconds: Vec<u32>,
}

/// Values whose units the facts do not state.
#[derive(Debug, Clone, PartialEq)]
pub struct SportPace {
    pub step_frequency: u32,
    pub stride: u32,
    pub average_speed: f32,
    pub average_pace: u32,
    pub per_km: Vec<u32>,
}

/// Points `interval` apart, a unit the facts do not state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SportCurve {
    pub interval: u32,
    pub points: Vec<CurvePoint>,
}

/// A heart rate of 0 means no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurvePoint {
    pub heart_rate_bpm: i32,
    pub pace: i32,
}

/// The value of a FETCH_SPORT_DATA response or a MONITOR_SPORT_RECORD request.
pub fn decode_sport_result(value: &[u8]) -> Result<SportRecord, Error> {
    let result = decode_fields(value)?;
    let record =
        find_bytes(&result, RECORD_FIELD).ok_or(Error::MissingField { field: "record" })?;
    let fields = decode_fields(record)?;
    Ok(SportRecord {
        session_id: number(&fields, SESSION_ID_FIELD, "session_id")?,
        sport_type: number(&fields, TYPE_FIELD, "type")?,
        zone: decode_time_zone(find_bytes(&fields, ZONE_FIELD).unwrap_or_default())?,
        start: UnixSeconds(number(&fields, START_FIELD, "start_time")?),
        end: UnixSeconds(number(&fields, END_FIELD, "end_time")?),
        duration_seconds: number(&fields, DURATION_FIELD, "duration")?,
        totals: decode_totals(&fields)?,
        heart_rate: decode_heart_rate(&fields)?,
        pace: decode_pace(&fields)?,
        curve: decode_curve(&fields)?,
    })
}

/// A result with the session id of the record before it only adds curve points to that record.
pub fn merge_sport_records(records: Vec<SportRecord>) -> Vec<SportRecord> {
    let mut merged: Vec<SportRecord> = Vec::new();
    for record in records {
        match merged.last_mut() {
            Some(previous) if previous.session_id == record.session_id => {
                previous.curve.points.extend(record.curve.points);
            }
            _ => merged.push(record),
        }
    }
    merged
}

fn decode_totals(fields: &[Field<'_>]) -> Result<SportTotals, Error> {
    Ok(SportTotals {
        calories_cal: number(fields, CALORIE_FIELD, "calorie")?,
        distance_m: number(fields, DISTANCE_FIELD, "distance")?,
        steps: number(fields, STEP_FIELD, "step")?,
    })
}

fn decode_heart_rate(fields: &[Field<'_>]) -> Result<SportHeartRate, Error> {
    Ok(SportHeartRate {
        max_bpm: number(fields, MAX_HEART_RATE_FIELD, "max_heart_rate")?,
        min_bpm: number(fields, MIN_HEART_RATE_FIELD, "min_heart_rate")?,
        average_bpm: number(fields, AVG_HEART_RATE_FIELD, "avg_heart_rate")?,
        zone_seconds: numbers(fields, HEART_RATE_SECTIONS_FIELD, "heart_rate_sections")?,
    })
}

fn decode_pace(fields: &[Field<'_>]) -> Result<SportPace, Error> {
    Ok(SportPace {
        step_frequency: number(fields, STEP_FREQUENCY_FIELD, "step_frequency")?,
        stride: number(fields, STEP_STRIDES_FIELD, "step_strides")?,
        average_speed: f32::from_bits(find_fixed32(fields, AVG_SPEED_FIELD).unwrap_or(0)),
        average_pace: number(fields, AVG_PACE_FIELD, "avg_pace")?,
        per_km: numbers(fields, PACE_KM_FIELD, "pace_km")?,
    })
}

fn decode_curve(fields: &[Field<'_>]) -> Result<SportCurve, Error> {
    Ok(SportCurve {
        interval: number(fields, ITEM_INTERVAL_FIELD, "item_interval")?,
        points: find_all_bytes(fields, ITEMS_FIELD)
            .into_iter()
            .map(decode_curve_point)
            .collect::<Result<_, _>>()?,
    })
}

fn decode_curve_point(bytes: &[u8]) -> Result<CurvePoint, Error> {
    let fields = decode_fields(bytes)?;
    Ok(CurvePoint {
        heart_rate_bpm: int32(&fields, ITEM_HEART_RATE_FIELD, "heartrate")?,
        pace: int32(&fields, ITEM_PACE_FIELD, "paces")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = concat!(
        "0a7a0a120a0c417369612f4b6f6c6b61746110b0b5021007180120a89caed80628b0aaaed80630880e3890",
        "a10f40882748f02e50a001585f60aa01685a708c01783c787878ac0278d80478f40378dc0180013c8a0105",
        "087810e8028a010d080010ffffffffffffffffff019501000028419801d702a20104d402d902"
    );
    const CONTINUATION: &str = "0a0b10078a010608820110de02";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn point(heart_rate_bpm: i32, pace: i32) -> CurvePoint {
        CurvePoint {
            heart_rate_bpm,
            pace,
        }
    }

    fn run() -> SportRecord {
        decode_sport_result(&hex(RUN)).unwrap()
    }

    #[test]
    fn decodes_every_sport_record_field() {
        assert_eq!(
            run(),
            SportRecord {
                session_id: 7,
                sport_type: 1,
                zone: TimeZone {
                    id: "Asia/Kolkata".to_string(),
                    offset_seconds: 19_800,
                    dst_savings_seconds: 0,
                },
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_921_200),
                duration_seconds: 1_800,
                totals: SportTotals {
                    calories_cal: 250_000,
                    distance_m: 5_000,
                    steps: 6_000,
                },
                heart_rate: SportHeartRate {
                    max_bpm: 170,
                    min_bpm: 90,
                    average_bpm: 140,
                    zone_seconds: vec![60, 120, 300, 600, 500, 220],
                },
                pace: SportPace {
                    step_frequency: 160,
                    stride: 95,
                    average_speed: 10.5,
                    average_pace: 343,
                    per_km: vec![340, 345],
                },
                curve: SportCurve {
                    interval: 60,
                    points: vec![point(120, 360), point(0, -1)],
                },
            }
        );
    }

    #[test]
    fn rejects_a_result_without_a_record() {
        assert_eq!(
            decode_sport_result(&[]),
            Err(Error::MissingField { field: "record" })
        );
    }

    #[test]
    fn adds_a_continuation_to_the_record_before_it() {
        let continuation = decode_sport_result(&hex(CONTINUATION)).unwrap();
        let merged = merge_sport_records(vec![run(), continuation]);

        assert_eq!(
            merged
                .iter()
                .map(|record| record.curve.points.clone())
                .collect::<Vec<_>>(),
            vec![vec![point(120, 360), point(0, -1), point(130, 350)]]
        );
    }

    #[test]
    fn keeps_records_of_other_sessions_apart() {
        let mut other = run();
        other.session_id = 8;

        assert_eq!(merge_sport_records(vec![run(), other]).len(), 2);
    }
}
