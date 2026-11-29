use super::Error;
use crate::protobuf::{Field, decode_fields, find_all_bytes, find_bytes, find_fixed32};
use crate::ryeex_family::{
    CurvePoint, SportCurve, SportHeartRate, SportPace, SportTotals, int32, number, numbers, text,
};
use crate::time::UnixSeconds;

const RECORD_FIELD: u32 = 1;
const TIMEZONE_FIELD: u32 = 1;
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
const INTERVAL_FIELD: u32 = 17;
const AVG_SPEED_FIELD: u32 = 18;
const AVG_PACE_FIELD: u32 = 19;
const PACE_KM_FIELD: u32 = 20;
const VALUES_FIELD: u32 = 21;
const SESSION_ID_FIELD: u32 = 34;
const VALUE_HEART_RATE_FIELD: u32 = 1;
const VALUE_PACE_FIELD: u32 = 2;

/// A workout whose zone is the Java time zone id it was recorded in.
pub type SportRecord = crate::ryeex_family::SportRecord<String>;

/// The value of a DEV_RESULT_SPORT_DATA response: one record, or a continuation to merge.
pub fn decode_sport_result(value: &[u8]) -> Result<SportRecord, Error> {
    let result = decode_fields(value)?;
    let record = find_bytes(&result, RECORD_FIELD).ok_or(Error::MissingField {
        field: "sport_record",
    })?;
    let fields = decode_fields(record)?;
    Ok(SportRecord {
        session_id: number(&fields, SESSION_ID_FIELD, "session_id")?,
        sport_type: number(&fields, TYPE_FIELD, "type")?,
        zone: text(&fields, TIMEZONE_FIELD),
        start: UnixSeconds(number(&fields, START_FIELD, "start_time")?),
        end: UnixSeconds(number(&fields, END_FIELD, "end_time")?),
        duration_seconds: number(&fields, DURATION_FIELD, "duration")?,
        totals: decode_totals(&fields)?,
        heart_rate: decode_heart_rate(&fields)?,
        pace: decode_pace(&fields)?,
        curve: decode_curve(&fields)?,
    })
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
        interval: number(fields, INTERVAL_FIELD, "interval")?,
        points: find_all_bytes(fields, VALUES_FIELD)
            .into_iter()
            .map(decode_curve_point)
            .collect::<Result<_, _>>()?,
    })
}

fn decode_curve_point(bytes: &[u8]) -> Result<CurvePoint, Error> {
    let fields = decode_fields(bytes)?;
    Ok(CurvePoint {
        heart_rate_bpm: int32(&fields, VALUE_HEART_RATE_FIELD, "heart_rates")?,
        pace: int32(&fields, VALUE_PACE_FIELD, "paces")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = concat!(
        "0a760a0c417369612f4b6f6c6b617461180120a89caed80628b0aaaed80630880e3890a10f408827",
        "48f02e50a001585f60aa01685a708c01783c787878ac0278d80478f40378dc0188013c9501000028",
        "419801d702a001d402a001d902aa0105087810e802aa010d080010ffffffffffffffffff01900207"
    );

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

    #[test]
    fn decodes_every_sport_record_field() {
        assert_eq!(
            decode_sport_result(&hex(RUN)),
            Ok(SportRecord {
                session_id: 7,
                sport_type: 1,
                zone: "Asia/Kolkata".to_string(),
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
            })
        );
    }

    #[test]
    fn rejects_a_result_without_a_record() {
        assert_eq!(
            decode_sport_result(&[]),
            Err(Error::MissingField {
                field: "sport_record"
            })
        );
    }
}
