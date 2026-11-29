use super::Error;
use super::message::number;
use super::records::record_time;
use crate::protobuf::{Field, find_varint};
use crate::time::UnixSeconds;

const SPORT_FIELD: u32 = 1;
const BEGIN_FIELD: u32 = 2;
const END_FIELD: u32 = 3;
const STEPS_FIELD: u32 = 4;
const CALORIES_FIELD: u32 = 5;
const DISTANCE_FIELD: u32 = 6;
const DURATION_FIELD: u32 = 7;
const TRAINING_EFFECT_NORMAL_FIELD: u32 = 8;
const TRAINING_EFFECT_WARM_UP_FIELD: u32 = 9;
const TRAINING_EFFECT_FAT_CONSUMPTION_FIELD: u32 = 10;
const TRAINING_EFFECT_AEROBIC_FIELD: u32 = 11;
const TRAINING_EFFECT_ANAEROBIC_FIELD: u32 = 12;
const TRAINING_EFFECT_LIMIT_FIELD: u32 = 13;
const AVERAGE_HEART_RATE_FIELD: u32 = 14;
const AVERAGE_SPEED_FIELD: u32 = 16;
const AVERAGE_PACE_FIELD: u32 = 17;
const AVERAGE_STEP_FREQUENCY_FIELD: u32 = 18;
const AVERAGE_STRIDE_FIELD: u32 = 19;
const AVERAGE_ALTITUDE_FIELD: u32 = 20;
const MAXIMUM_HEART_RATE_FIELD: u32 = 21;
const MINIMUM_HEART_RATE_FIELD: u32 = 22;

/// One workout summary; `sport` is the vendor's sport-type code. Calories are in cal (1000 to a kcal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutRecord {
    pub sport: u64,
    pub begins_at: UnixSeconds,
    pub ends_at: UnixSeconds,
    pub steps: u32,
    pub calories_cal: u32,
    pub distance_cm: u32,
    pub duration_seconds: u32,
    pub heart_rate: WorkoutHeartRate,
    pub training_effect: TrainingEffect,
    pub averages: WorkoutAverages,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutHeartRate {
    pub average_bpm: u32,
    pub maximum_bpm: u32,
    pub minimum_bpm: u32,
}

/// Training-effect values whose scale the vendor does not document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrainingEffect {
    pub normal: u32,
    pub warm_up: u32,
    pub fat_consumption: u32,
    pub aerobic: u32,
    pub anaerobic: u32,
    pub limit: u32,
}

/// Averages whose units the vendor does not document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutAverages {
    pub speed: u32,
    pub pace: u32,
    pub step_frequency: u32,
    pub stride: u32,
    pub altitude: u32,
}

/// `None` when either end of the workout carries the bad-record time.
pub(super) fn workout_record(fields: &[Field<'_>]) -> Result<Option<WorkoutRecord>, Error> {
    let begins_at = record_time(fields, BEGIN_FIELD, "begin_time_stamp")?;
    let ends_at = record_time(fields, END_FIELD, "end_time_stamp")?;
    let (Some(begins_at), Some(ends_at)) = (begins_at, ends_at) else {
        return Ok(None);
    };
    Ok(Some(WorkoutRecord {
        sport: find_varint(fields, SPORT_FIELD).unwrap_or(0),
        begins_at,
        ends_at,
        steps: number(fields, STEPS_FIELD, "steps")?,
        calories_cal: number(fields, CALORIES_FIELD, "calorie")?,
        distance_cm: number(fields, DISTANCE_FIELD, "distance")?,
        duration_seconds: number(fields, DURATION_FIELD, "duration")?,
        heart_rate: heart_rate(fields)?,
        training_effect: training_effect(fields)?,
        averages: averages(fields)?,
    }))
}

fn heart_rate(fields: &[Field<'_>]) -> Result<WorkoutHeartRate, Error> {
    Ok(WorkoutHeartRate {
        average_bpm: number(fields, AVERAGE_HEART_RATE_FIELD, "average_heart_rate")?,
        maximum_bpm: number(fields, MAXIMUM_HEART_RATE_FIELD, "average_heart_rate_max")?,
        minimum_bpm: number(fields, MINIMUM_HEART_RATE_FIELD, "average_heart_rate_min")?,
    })
}

fn training_effect(fields: &[Field<'_>]) -> Result<TrainingEffect, Error> {
    Ok(TrainingEffect {
        normal: number(
            fields,
            TRAINING_EFFECT_NORMAL_FIELD,
            "training_effect_normal",
        )?,
        warm_up: number(
            fields,
            TRAINING_EFFECT_WARM_UP_FIELD,
            "training_effect_warmUp",
        )?,
        fat_consumption: number(
            fields,
            TRAINING_EFFECT_FAT_CONSUMPTION_FIELD,
            "training_effect_fatconsumption",
        )?,
        aerobic: number(
            fields,
            TRAINING_EFFECT_AEROBIC_FIELD,
            "training_effect_aerobic",
        )?,
        anaerobic: number(
            fields,
            TRAINING_EFFECT_ANAEROBIC_FIELD,
            "training_effect_anaerobic",
        )?,
        limit: number(fields, TRAINING_EFFECT_LIMIT_FIELD, "training_effect_limit")?,
    })
}

fn averages(fields: &[Field<'_>]) -> Result<WorkoutAverages, Error> {
    Ok(WorkoutAverages {
        speed: number(fields, AVERAGE_SPEED_FIELD, "average_speed")?,
        pace: number(fields, AVERAGE_PACE_FIELD, "average_pace")?,
        step_frequency: number(fields, AVERAGE_STEP_FREQUENCY_FIELD, "average_step_freq")?,
        stride: number(fields, AVERAGE_STRIDE_FIELD, "average_stride")?,
        altitude: number(fields, AVERAGE_ALTITUDE_FIELD, "average_altitude")?,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Frame, History, decode_history};
    use super::*;

    fn workouts(payload: &[u8]) -> Result<History, Error> {
        decode_history(&Frame {
            command: 3005,
            payload: payload.to_vec(),
        })
    }

    #[test]
    fn decodes_a_workout_summary_and_skips_its_float_temperature() {
        let payload = [
            0x08, 0x03, 0x12, 0x47, 0x08, 0x05, 0x10, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x18, 0xB0,
            0xAA, 0xAE, 0xD8, 0x06, 0x20, 0xE0, 0x12, 0x28, 0xF0, 0x93, 0x09, 0x30, 0xC0, 0x9A,
            0x0C, 0x38, 0x88, 0x0E, 0x40, 0x01, 0x48, 0x02, 0x50, 0x03, 0x58, 0x04, 0x60, 0x05,
            0x68, 0x06, 0x70, 0x80, 0x01, 0x7D, 0x00, 0x00, 0xF4, 0x41, 0x80, 0x01, 0x07, 0x88,
            0x01, 0x08, 0x90, 0x01, 0xA0, 0x01, 0x98, 0x01, 0x4B, 0xA0, 0x01, 0x0C, 0xA8, 0x01,
            0xA5, 0x01, 0xB0, 0x01, 0x5A,
        ];

        assert_eq!(
            workouts(&payload),
            Ok(History::Workouts(vec![WorkoutRecord {
                sport: 5,
                begins_at: UnixSeconds(1_795_919_400),
                ends_at: UnixSeconds(1_795_921_200),
                steps: 2_400,
                calories_cal: 150_000,
                distance_cm: 200_000,
                duration_seconds: 1_800,
                heart_rate: WorkoutHeartRate {
                    average_bpm: 128,
                    maximum_bpm: 165,
                    minimum_bpm: 90,
                },
                training_effect: TrainingEffect {
                    normal: 1,
                    warm_up: 2,
                    fat_consumption: 3,
                    aerobic: 4,
                    anaerobic: 5,
                    limit: 6,
                },
                averages: WorkoutAverages {
                    speed: 7,
                    pace: 8,
                    step_frequency: 160,
                    stride: 75,
                    altitude: 12,
                },
            }]))
        );
    }

    #[test]
    fn drops_a_workout_whose_end_carries_the_bad_time() {
        let payload = [
            0x12, 0x0E, 0x08, 0x05, 0x10, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x18, 0xFF, 0xFF, 0xFF,
            0xFF, 0x0F,
        ];

        assert_eq!(workouts(&payload), Ok(History::Workouts(vec![])));
    }
}
