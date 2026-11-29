use std::ops::Range;

use super::message::number;
use super::workouts::{WorkoutRecord, workout_record};
use super::{Error, Frame};
use crate::protobuf::{Field, decode_fields, find_all_bytes, find_varint};
use crate::readings::{Measurement, Sample};
use crate::time::{UnixSeconds, UtcOffset};

const ACTIVITY_DATA: u16 = 3001;
const SLEEP_DATA: u16 = 3002;
const HEART_RATE_DATA: u16 = 3003;
const WORKOUT_DATA: u16 = 3005;
const SPO2_DATA: u16 = 3006;
const STRESS_DATA: u16 = 3007;
const RESTING_HEART_RATE_DATA: u16 = 3010;
const RECORD_FIELD: u32 = 2;
const TIME_FIELD: u32 = 1;
const VALUE_FIELD: u32 = 2;
const ACTIVITY_STEPS_FIELD: u32 = 2;
const ACTIVITY_CALORIES_FIELD: u32 = 3;
const ACTIVITY_DISTANCE_FIELD: u32 = 4;
const ACTIVITY_DURATION_FIELD: u32 = 5;
const ACTIVITY_HEART_RATE_FIELD: u32 = 6;
const SLEEP_NODE_FIELD: u32 = 2;
const STRESS_LEVEL_FIELD: u32 = 3;
/// The time a record carries when the watch marks it bad.
const BAD_RECORD_TIME: u32 = u32::MAX;
const CENTIMETRES_PER_METRE: u32 = 100;
const CALORIES_PER_KILOCALORIE: u32 = 1_000;
const HIGHEST_STRESS_SCORE: u32 = 100;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_DAY: i64 = 86_400;
/// Heart rate, SpO2 and stress readings the vendor SDK keeps.
const VALID_READING: Range<u32> = 1..65_535;

/// The records of one 8803 frame; ack every frame with `history_ack`, decoded or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum History {
    Activity(Vec<ActivityRecord>),
    Sleep(Vec<SleepRecord>),
    HeartRate(Vec<HeartRateRecord>),
    Workouts(Vec<WorkoutRecord>),
    Spo2(Vec<Spo2Record>),
    Stress(Vec<StressRecord>),
    RestingHeartRate(Vec<RestingHeartRateRecord>),
    /// GPS, cadence, pace, sleep score and workout heart rate.
    NotDecoded {
        command: u16,
    },
}

/// The vendor app files each record under its minute and adds them up per hour.
/// Calories are in cal (1000 to a kcal); the duration is in seconds, inferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityRecord {
    pub at: UnixSeconds,
    pub steps: u32,
    pub calories_cal: u32,
    pub distance_cm: u32,
    pub duration: u32,
    pub average_bpm: u32,
}

impl ActivityRecord {
    /// The steps, the distance in metres and the active energy in kilocalories (rounded half up), all filed under
    /// the record's time; the span a record covers is not documented, so the samples have none.
    pub fn samples(&self) -> [Sample; 3] {
        [
            Measurement::StepCount(self.steps),
            Measurement::Distance {
                meters: rounded_quotient(self.distance_cm, CENTIMETRES_PER_METRE),
            },
            Measurement::ActiveEnergy {
                kilocalories: rounded_quotient(self.calories_cal, CALORIES_PER_KILOCALORIE),
            },
        ]
        .map(|measurement| instant_sample(self.at, measurement))
    }
}

fn rounded_quotient(dividend: u32, divisor: u32) -> u32 {
    dividend.saturating_add(divisor / 2) / divisor
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepNode {
    Activity,
    Enter,
    Wake,
    Rem,
    Light,
    Deep,
    Quit,
    Unknown,
    Summary,
    Other(u64),
}

impl From<u64> for SleepNode {
    fn from(code: u64) -> Self {
        match code {
            0 => SleepNode::Activity,
            1 => SleepNode::Enter,
            2 => SleepNode::Wake,
            3 => SleepNode::Rem,
            4 => SleepNode::Light,
            5 => SleepNode::Deep,
            6 => SleepNode::Quit,
            7 => SleepNode::Unknown,
            8 => SleepNode::Summary,
            other => SleepNode::Other(other),
        }
    }
}

/// A node that starts at `at` and lasts until the next record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepRecord {
    pub at: UnixSeconds,
    pub node: SleepNode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateRecord {
    pub at: UnixSeconds,
    pub bpm: u32,
}

impl HeartRateRecord {
    /// `None` for a reading above 255, which a sample cannot hold.
    pub fn sample(&self) -> Option<Sample> {
        let bpm = u8::try_from(self.bpm).ok()?;
        Some(instant_sample(self.at, Measurement::HeartRate { bpm }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Record {
    pub at: UnixSeconds,
    pub percent: u32,
}

impl Spo2Record {
    /// `None` for a reading above 255, which a sample cannot hold.
    pub fn sample(&self) -> Option<Sample> {
        let percent = u8::try_from(self.percent).ok()?;
        Some(instant_sample(
            self.at,
            Measurement::OxygenSaturation { percent },
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StressLevel {
    Unknown,
    Relaxed,
    Normal,
    Medium,
    High,
    Other(u64),
}

impl From<u64> for StressLevel {
    fn from(code: u64) -> Self {
        match code {
            0 => StressLevel::Unknown,
            1 => StressLevel::Relaxed,
            2 => StressLevel::Normal,
            3 => StressLevel::Medium,
            4 => StressLevel::High,
            other => StressLevel::Other(other),
        }
    }
}

/// `value` is a 0 to 100 score; the watch's own `level` is kept, though its thresholds are unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressRecord {
    pub at: UnixSeconds,
    pub value: u32,
    pub level: StressLevel,
}

impl StressRecord {
    /// `None` for a value above 100, which is not a score.
    pub fn sample(&self) -> Option<Sample> {
        let score = u8::try_from(self.value)
            .ok()
            .filter(|score| u32::from(*score) <= HIGHEST_STRESS_SCORE)?;
        Some(instant_sample(self.at, Measurement::Stress { score }))
    }
}

/// The watch's resting heart rate for the day of `at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestingHeartRateRecord {
    pub at: UnixSeconds,
    pub bpm: u32,
}

impl RestingHeartRateRecord {
    /// The rate over the whole local day of `at` in the phone's zone; `None` for a rate above 255 or a day outside
    /// the instants a sample can hold.
    pub fn sample(&self, offset: UtcOffset) -> Option<Sample> {
        let bpm = u8::try_from(self.bpm).ok()?;
        let offset_seconds = i64::from(offset.minutes) * SECONDS_PER_MINUTE;
        let local = i64::from(self.at.0) + offset_seconds;
        let midnight = local - local.rem_euclid(SECONDS_PER_DAY) - offset_seconds;
        Some(Sample {
            start: UnixSeconds(u32::try_from(midnight).ok()?),
            end: UnixSeconds(u32::try_from(midnight + SECONDS_PER_DAY).ok()?),
            measurement: Measurement::RestingHeartRate { bpm },
        })
    }
}

/// Drops the records the watch marks bad and the readings the vendor SDK drops.
pub fn decode_history(frame: &Frame) -> Result<History, Error> {
    let fields = decode_fields(&frame.payload)?;
    let records = find_all_bytes(&fields, RECORD_FIELD);
    match frame.command {
        ACTIVITY_DATA => decode_records(&records, activity_record).map(History::Activity),
        SLEEP_DATA => decode_records(&records, sleep_record).map(History::Sleep),
        HEART_RATE_DATA => decode_records(&records, heart_rate_record).map(History::HeartRate),
        WORKOUT_DATA => decode_records(&records, workout_record).map(History::Workouts),
        SPO2_DATA => decode_records(&records, spo2_record).map(History::Spo2),
        STRESS_DATA => decode_records(&records, stress_record).map(History::Stress),
        RESTING_HEART_RATE_DATA => {
            decode_records(&records, resting_heart_rate_record).map(History::RestingHeartRate)
        }
        command => Ok(History::NotDecoded { command }),
    }
}

fn decode_records<T>(
    records: &[&[u8]],
    decode: fn(&[Field<'_>]) -> Result<Option<T>, Error>,
) -> Result<Vec<T>, Error> {
    records
        .iter()
        .filter_map(|bytes| match decode_fields(bytes) {
            Ok(fields) => decode(&fields).transpose(),
            Err(error) => Some(Err(error.into())),
        })
        .collect()
}

fn activity_record(fields: &[Field<'_>]) -> Result<Option<ActivityRecord>, Error> {
    let Some(at) = record_time(fields, TIME_FIELD, "time_stamp")? else {
        return Ok(None);
    };
    Ok(Some(ActivityRecord {
        at,
        steps: number(fields, ACTIVITY_STEPS_FIELD, "steps")?,
        calories_cal: number(fields, ACTIVITY_CALORIES_FIELD, "calorie")?,
        distance_cm: number(fields, ACTIVITY_DISTANCE_FIELD, "distance")?,
        duration: number(fields, ACTIVITY_DURATION_FIELD, "duration")?,
        average_bpm: number(fields, ACTIVITY_HEART_RATE_FIELD, "average_heart_rate")?,
    }))
}

fn sleep_record(fields: &[Field<'_>]) -> Result<Option<SleepRecord>, Error> {
    let node = SleepNode::from(find_varint(fields, SLEEP_NODE_FIELD).unwrap_or(0));
    Ok(record_time(fields, TIME_FIELD, "time_stamp")?.map(|at| SleepRecord { at, node }))
}

fn heart_rate_record(fields: &[Field<'_>]) -> Result<Option<HeartRateRecord>, Error> {
    Ok(timed_reading(fields)?.map(|(at, bpm)| HeartRateRecord { at, bpm }))
}

fn spo2_record(fields: &[Field<'_>]) -> Result<Option<Spo2Record>, Error> {
    Ok(timed_reading(fields)?.map(|(at, percent)| Spo2Record { at, percent }))
}

fn stress_record(fields: &[Field<'_>]) -> Result<Option<StressRecord>, Error> {
    let level = StressLevel::from(find_varint(fields, STRESS_LEVEL_FIELD).unwrap_or(0));
    Ok(timed_reading(fields)?.map(|(at, value)| StressRecord { at, value, level }))
}

fn resting_heart_rate_record(
    fields: &[Field<'_>],
) -> Result<Option<RestingHeartRateRecord>, Error> {
    Ok(timed_reading(fields)?.map(|(at, bpm)| RestingHeartRateRecord { at, bpm }))
}

/// A time and a value in fields 1 and 2, unless the record is bad or the value is out of range.
fn timed_reading(fields: &[Field<'_>]) -> Result<Option<(UnixSeconds, u32)>, Error> {
    let at = record_time(fields, TIME_FIELD, "time_stamp")?;
    let value = number(fields, VALUE_FIELD, "value")?;
    Ok(at
        .filter(|_| VALID_READING.contains(&value))
        .map(|at| (at, value)))
}

fn instant_sample(at: UnixSeconds, measurement: Measurement) -> Sample {
    Sample {
        start: at,
        end: at,
        measurement,
    }
}

/// Unix seconds, or `None` for the time that marks a bad record.
pub(super) fn record_time(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<Option<UnixSeconds>, Error> {
    let seconds = number(fields, field_number, name)?;
    Ok((seconds != BAD_RECORD_TIME).then_some(UnixSeconds(seconds)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EIGHT_AM_IN_INDIA: UnixSeconds = UnixSeconds(1_795_919_400);

    fn history(command: u16, payload: &[u8]) -> Result<History, Error> {
        decode_history(&Frame {
            command,
            payload: payload.to_vec(),
        })
    }

    #[test]
    fn decodes_an_activity_record() {
        let payload = [
            0x08, 0x02, 0x12, 0x12, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10, 0x78, 0x18, 0x94,
            0x23, 0x20, 0xA8, 0x46, 0x28, 0x3C, 0x30, 0x5C,
        ];

        assert_eq!(
            history(3001, &payload),
            Ok(History::Activity(vec![ActivityRecord {
                at: EIGHT_AM_IN_INDIA,
                steps: 120,
                calories_cal: 4_500,
                distance_cm: 9_000,
                duration: 60,
                average_bpm: 92,
            }]))
        );
    }

    #[test]
    fn decodes_sleep_nodes_in_order() {
        let payload = [
            0x08, 0x03, 0x12, 0x08, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10, 0x04, 0x12, 0x08,
            0x08, 0xB0, 0xAA, 0xAE, 0xD8, 0x06, 0x10, 0x05,
        ];

        assert_eq!(
            history(3002, &payload),
            Ok(History::Sleep(vec![
                SleepRecord {
                    at: EIGHT_AM_IN_INDIA,
                    node: SleepNode::Light
                },
                SleepRecord {
                    at: UnixSeconds(1_795_921_200),
                    node: SleepNode::Deep
                },
            ]))
        );
    }

    #[test]
    fn maps_every_sleep_node_code() {
        let nodes: Vec<SleepNode> = (0..=9).map(SleepNode::from).collect();

        assert_eq!(
            nodes,
            vec![
                SleepNode::Activity,
                SleepNode::Enter,
                SleepNode::Wake,
                SleepNode::Rem,
                SleepNode::Light,
                SleepNode::Deep,
                SleepNode::Quit,
                SleepNode::Unknown,
                SleepNode::Summary,
                SleepNode::Other(9),
            ]
        );
    }

    #[test]
    fn drops_a_record_marked_with_the_bad_time() {
        let payload = [
            0x08, 0x01, 0x12, 0x08, 0x08, 0xFF, 0xFF, 0xFF, 0xFF, 0x0F, 0x10, 0x46, 0x12, 0x08,
            0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10, 0x48,
        ];

        assert_eq!(
            history(3003, &payload),
            Ok(History::HeartRate(vec![HeartRateRecord {
                at: EIGHT_AM_IN_INDIA,
                bpm: 72
            }]))
        );
    }

    #[test]
    fn keeps_only_readings_from_1_to_65534() {
        let payload = [
            0x12, 0x06, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x12, 0x0A, 0x08, 0xA8, 0x9C, 0xAE,
            0xD8, 0x06, 0x10, 0xFE, 0xFF, 0x03, 0x12, 0x0A, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06,
            0x10, 0xFF, 0xFF, 0x03,
        ];

        assert_eq!(
            history(3003, &payload),
            Ok(History::HeartRate(vec![HeartRateRecord {
                at: EIGHT_AM_IN_INDIA,
                bpm: 65_534
            }]))
        );
    }

    #[test]
    fn decodes_an_spo2_reading() {
        let payload = [0x12, 0x08, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10, 0x61];

        assert_eq!(
            history(3006, &payload),
            Ok(History::Spo2(vec![Spo2Record {
                at: EIGHT_AM_IN_INDIA,
                percent: 97
            }]))
        );
    }

    #[test]
    fn decodes_a_stress_reading_with_its_level() {
        let payload = [
            0x12, 0x0A, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10, 0x2A, 0x18, 0x02,
        ];

        assert_eq!(
            history(3007, &payload),
            Ok(History::Stress(vec![StressRecord {
                at: EIGHT_AM_IN_INDIA,
                value: 42,
                level: StressLevel::Normal
            }]))
        );
    }

    #[test]
    fn maps_every_stress_level_code() {
        let levels: Vec<StressLevel> = (0..=5).map(StressLevel::from).collect();

        assert_eq!(
            levels,
            vec![
                StressLevel::Unknown,
                StressLevel::Relaxed,
                StressLevel::Normal,
                StressLevel::Medium,
                StressLevel::High,
                StressLevel::Other(5),
            ]
        );
    }

    #[test]
    fn leaves_gps_and_other_types_undecoded() {
        assert_eq!(
            history(3004, &[0x08, 0x02]),
            Ok(History::NotDecoded { command: 3004 })
        );
    }

    #[test]
    fn files_an_activity_records_steps_at_its_time() {
        let record = ActivityRecord {
            at: EIGHT_AM_IN_INDIA,
            steps: 120,
            calories_cal: 4_500,
            distance_cm: 9_000,
            duration: 60,
            average_bpm: 92,
        };

        assert_eq!(
            record.samples()[0],
            Sample {
                start: EIGHT_AM_IN_INDIA,
                end: EIGHT_AM_IN_INDIA,
                measurement: Measurement::StepCount(120),
            }
        );
    }

    fn activity(calories_cal: u32, distance_cm: u32) -> ActivityRecord {
        ActivityRecord {
            at: EIGHT_AM_IN_INDIA,
            steps: 120,
            calories_cal,
            distance_cm,
            duration: 60,
            average_bpm: 92,
        }
    }

    #[test]
    fn files_an_activity_records_distance_in_meters_at_its_time() {
        assert_eq!(
            activity(0, 9_000).samples()[1],
            Sample {
                start: EIGHT_AM_IN_INDIA,
                end: EIGHT_AM_IN_INDIA,
                measurement: Measurement::Distance { meters: 90 },
            }
        );
    }

    #[test]
    fn rounds_a_distance_of_149_centimetres_down_to_a_meter() {
        assert_eq!(
            activity(0, 149).samples()[1].measurement,
            Measurement::Distance { meters: 1 }
        );
    }

    #[test]
    fn rounds_a_distance_of_150_centimetres_up_to_two_meters() {
        assert_eq!(
            activity(0, 150).samples()[1].measurement,
            Measurement::Distance { meters: 2 }
        );
    }

    #[test]
    fn files_an_activity_records_calories_as_kilocalories_rounded_half_up() {
        assert_eq!(
            activity(4_500, 0).samples()[2],
            Sample {
                start: EIGHT_AM_IN_INDIA,
                end: EIGHT_AM_IN_INDIA,
                measurement: Measurement::ActiveEnergy { kilocalories: 5 },
            }
        );
    }

    #[test]
    fn rounds_499_calories_down_to_no_kilocalorie() {
        assert_eq!(
            activity(499, 0).samples()[2].measurement,
            Measurement::ActiveEnergy { kilocalories: 0 }
        );
    }

    #[test]
    fn keeps_the_largest_calorie_count_from_overflowing() {
        assert_eq!(
            activity(u32::MAX, 0).samples()[2].measurement,
            Measurement::ActiveEnergy {
                kilocalories: 4_294_967
            }
        );
    }

    #[test]
    fn decodes_a_resting_heart_rate_record() {
        let payload = [
            0x08, 0x03, 0x12, 0x08, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10, 0x3A,
        ];

        assert_eq!(
            history(3010, &payload),
            Ok(History::RestingHeartRate(vec![RestingHeartRateRecord {
                at: EIGHT_AM_IN_INDIA,
                bpm: 58
            }]))
        );
    }

    #[test]
    fn skips_a_resting_heart_rate_above_255() {
        let record = RestingHeartRateRecord {
            at: EIGHT_AM_IN_INDIA,
            bpm: 256,
        };

        assert_eq!(record.sample(UtcOffset { minutes: 330 }), None);
    }

    #[test]
    fn turns_a_heart_rate_record_into_an_instant_sample() {
        let record = HeartRateRecord {
            at: EIGHT_AM_IN_INDIA,
            bpm: 255,
        };

        assert_eq!(
            record.sample(),
            Some(Sample {
                start: EIGHT_AM_IN_INDIA,
                end: EIGHT_AM_IN_INDIA,
                measurement: Measurement::HeartRate { bpm: 255 },
            })
        );
    }

    #[test]
    fn leaves_out_a_heart_rate_above_255() {
        let record = HeartRateRecord {
            at: EIGHT_AM_IN_INDIA,
            bpm: 256,
        };

        assert_eq!(record.sample(), None);
    }

    #[test]
    fn turns_an_spo2_record_into_an_instant_sample() {
        let record = Spo2Record {
            at: EIGHT_AM_IN_INDIA,
            percent: 97,
        };

        assert_eq!(
            record.sample(),
            Some(Sample {
                start: EIGHT_AM_IN_INDIA,
                end: EIGHT_AM_IN_INDIA,
                measurement: Measurement::OxygenSaturation { percent: 97 },
            })
        );
    }

    #[test]
    fn leaves_out_an_spo2_reading_above_255() {
        let record = Spo2Record {
            at: EIGHT_AM_IN_INDIA,
            percent: 256,
        };

        assert_eq!(record.sample(), None);
    }

    #[test]
    fn reports_a_malformed_record() {
        assert_eq!(
            history(3003, &[0x12, 0x01, 0x08]),
            Err(Error::Protobuf(crate::protobuf::Error::Truncated))
        );
    }
}
