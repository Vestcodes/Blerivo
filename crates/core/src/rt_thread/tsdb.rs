use serde_json::Value;

use super::json::parse_json;
use super::{Error, Ubjson, decode_ubjson, encode_request, encode_ubjson};
use crate::readings::{Measurement, Sample, SleepStage};
use crate::time::UnixSeconds;

const QUERY_COUNT: &str = "tsdb_query_count";
const QUERY: &str = "tsdb_query";
const FOUND: i64 = 0;
const ALL_RECORDS: i64 = -1;
const SECONDS_PER_MINUTE: u32 = 60;
const CALORIES_PER_KILOCALORIE: u32 = 1_000;
const LOWEST_STRESS_SCORE: u8 = 1;
const HIGHEST_STRESS_SCORE: u8 = 100;

/// A time-series file the watch keeps under /data/share/system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeSeries {
    Motion,
    HeartRate,
    Spo2,
    Stress,
    Sleep,
    SportsRecord,
    SportsGraph,
}

impl TimeSeries {
    fn path(self) -> &'static str {
        match self {
            TimeSeries::Motion => "/data/share/system/activity_motion",
            TimeSeries::HeartRate => "/data/share/system/activity_heartRate",
            TimeSeries::Spo2 => "/data/share/system/activity_spo2",
            TimeSeries::Stress => "/data/share/system/activity_stress",
            TimeSeries::Sleep => "/data/share/system/activity_sleep",
            TimeSeries::SportsRecord => "/data/share/system/sports_record",
            TimeSeries::SportsGraph => "/data/share/system/sports_graph",
        }
    }
}

/// Records from `index` on in [from, to]; `count` `None` asks for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TsdbQuery {
    pub series: TimeSeries,
    pub from: UnixSeconds,
    pub to: UnixSeconds,
    pub index: u32,
    pub count: Option<u32>,
}

/// One stored record: its time and its value, parsed as JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct TsdbRecord {
    pub at: UnixSeconds,
    pub value: Value,
}

/// `has_more` asks for the next page from `index + count`.
#[derive(Debug, Clone, PartialEq)]
pub struct TsdbPage {
    pub records: Vec<TsdbRecord>,
    pub has_more: bool,
}

/// Steps, calories (small calories, 1000 to the kcal) and distance (metres) per minute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotionMinutes {
    pub first_minute: UnixSeconds,
    pub steps: Vec<u32>,
    pub calories: Vec<u32>,
    pub distance: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressReading {
    pub at: UnixSeconds,
    pub score: i64,
    pub measure_type: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepChange {
    pub at: UnixSeconds,
    pub stage: SleepStage,
}

/// One session; stage minutes are copied as NoiseFit copies them, their unit only inferred.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepSession {
    pub kind: i64,
    pub start: UnixSeconds,
    pub end: UnixSeconds,
    pub awake_minutes: Option<i64>,
    pub rem_minutes: Option<i64>,
    pub light_minutes: Option<i64>,
    pub deep_minutes: Option<i64>,
    pub score: Option<i64>,
    pub changes: Vec<SleepChange>,
}

/// A workout summary; calories and distance keep the watch's undocumented units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkoutSummary {
    pub record_id: i64,
    pub workout_type: Option<i64>,
    pub start: UnixSeconds,
    pub end: UnixSeconds,
    pub steps: Option<i64>,
    pub calories: Option<i64>,
    pub distance: Option<i64>,
    pub average_heart_rate: Option<i64>,
    pub maximum_heart_rate: Option<i64>,
    pub minimum_heart_rate: Option<i64>,
    pub highest_spo2: Option<i64>,
    pub lowest_spo2: Option<i64>,
    pub graph_columns: Vec<i64>,
}

pub fn tsdb_count_request(
    packet_id: u8,
    series: TimeSeries,
    from: UnixSeconds,
    to: UnixSeconds,
) -> Vec<u8> {
    let input = Ubjson::object(vec![
        ("path", Ubjson::String(series.path().to_owned())),
        ("from", Ubjson::Integer(i64::from(from.0))),
        ("to", Ubjson::Integer(i64::from(to.0))),
    ]);
    encode_request(packet_id, QUERY_COUNT, &encode_ubjson(&input))
}

/// `event_id` is the phone's own callback id, which rides along in every query.
pub fn tsdb_query_request(packet_id: u8, query: TsdbQuery, event_id: &str) -> Vec<u8> {
    let count = query.count.map_or(ALL_RECORDS, i64::from);
    let input = Ubjson::object(vec![
        ("path", Ubjson::String(query.series.path().to_owned())),
        ("from", Ubjson::Integer(i64::from(query.from.0))),
        ("to", Ubjson::Integer(i64::from(query.to.0))),
        ("index", Ubjson::Integer(i64::from(query.index))),
        ("count", Ubjson::Integer(count)),
        ("_eventId", Ubjson::String(event_id.to_owned())),
        ("_module", Ubjson::String(QUERY.to_owned())),
    ]);
    encode_request(packet_id, QUERY, &encode_ubjson(&input))
}

/// The record count, or `None` when the watch has no such file.
pub fn decode_tsdb_count(output: &[u8]) -> Result<Option<u64>, Error> {
    let reply = decode_ubjson(output)?;
    if !is_found(&reply) {
        return Ok(None);
    }
    let count = reply
        .get("count")
        .and_then(Ubjson::as_i64)
        .ok_or(Error::MissingMember { name: "count" })?;
    u64::try_from(count)
        .map(Some)
        .map_err(|_| Error::MemberOutOfRange { name: "count" })
}

/// A page of records, or `None` when the watch has no such file.
pub fn decode_tsdb_page(output: &[u8]) -> Result<Option<TsdbPage>, Error> {
    let reply = decode_ubjson(output)?;
    if !is_found(&reply) {
        return Ok(None);
    }
    let records = match reply.get("records") {
        Some(Ubjson::Array(records)) => records.iter().map(decode_record).collect(),
        _ => Ok(Vec::new()),
    }?;
    Ok(Some(TsdbPage {
        records,
        has_more: reply.get("buf_is_full") == Some(&Ubjson::Bool(true)),
    }))
}

fn is_found(reply: &Ubjson) -> bool {
    reply.get("result").and_then(Ubjson::as_i64) == Some(FOUND)
}

fn decode_record(record: &Ubjson) -> Result<TsdbRecord, Error> {
    let at = record
        .get("ts")
        .and_then(Ubjson::as_i64)
        .ok_or(Error::MissingMember { name: "ts" })?;
    let value = match record.get("d") {
        Some(Ubjson::String(text)) => parse_json(text.as_bytes())?,
        Some(Ubjson::Integer(number)) => Value::from(*number),
        Some(Ubjson::Float(number)) => Value::from(*number),
        _ => return Err(Error::MissingMember { name: "d" }),
    };
    Ok(TsdbRecord {
        at: seconds(at, "ts")?,
        value,
    })
}

/// The minute lists start at `((sT - 60) / 60) * 60`.
pub fn decode_motion(record: &TsdbRecord) -> Result<MotionMinutes, Error> {
    let start = member(&record.value, "sT")?;
    let minute = i64::from(SECONDS_PER_MINUTE);
    let first_minute = (start - minute).div_euclid(minute) * minute;
    Ok(MotionMinutes {
        first_minute: seconds(first_minute, "sT")?,
        steps: numbers(&record.value, "sL")?,
        calories: numbers(&record.value, "cL")?,
        distance: numbers(&record.value, "dL")?,
    })
}

pub fn decode_stress(record: &TsdbRecord) -> Result<StressReading, Error> {
    Ok(StressReading {
        at: record.at,
        score: member(&record.value, "score")?,
        measure_type: record.value.get("measureType").and_then(Value::as_i64),
    })
}

pub fn decode_sleep(record: &TsdbRecord) -> Result<SleepSession, Error> {
    let value = &record.value;
    let changes = match value.get("states") {
        Some(Value::Array(states)) => states.iter().map(sleep_change).collect(),
        _ => Ok(Vec::new()),
    }?;
    Ok(SleepSession {
        kind: member(value, "type")?,
        start: seconds(member(value, "enter_sleep_stamp")?, "enter_sleep_stamp")?,
        end: seconds(member(value, "exit_sleep_stamp")?, "exit_sleep_stamp")?,
        awake_minutes: value.get("awake").and_then(Value::as_i64),
        rem_minutes: value.get("eye_move").and_then(Value::as_i64),
        light_minutes: value.get("light_sleep").and_then(Value::as_i64),
        deep_minutes: value.get("deep_sleep").and_then(Value::as_i64),
        score: value.get("score").and_then(Value::as_i64),
        changes,
    })
}

fn sleep_change(state: &Value) -> Result<SleepChange, Error> {
    Ok(SleepChange {
        at: seconds(member(state, "timestamp")?, "timestamp")?,
        stage: match member(state, "value")? {
            0 => SleepStage::Awake,
            1 => SleepStage::Rem,
            2 => SleepStage::Light,
            3 => SleepStage::Deep,
            other => SleepStage::Unknown(
                u8::try_from(other).map_err(|_| Error::MemberOutOfRange { name: "value" })?,
            ),
        },
    })
}

pub fn decode_workout(record: &TsdbRecord) -> Result<WorkoutSummary, Error> {
    let value = &record.value;
    let optional = |name: &str| value.get(name).and_then(Value::as_i64);
    Ok(WorkoutSummary {
        record_id: member(value, "recordId")?,
        workout_type: optional("workoutType"),
        start: seconds(member(value, "startTime")?, "startTime")?,
        end: seconds(member(value, "endTime")?, "endTime")?,
        steps: optional("step"),
        calories: optional("calorie"),
        distance: optional("distance"),
        average_heart_rate: optional("avgHeart"),
        maximum_heart_rate: optional("hrABSMaxPeak"),
        minimum_heart_rate: optional("hrABSMinPeak"),
        highest_spo2: optional("highestBloodOxygen"),
        lowest_spo2: optional("lowestBloodOxygen"),
        graph_columns: value
            .get("graphId")
            .and_then(Value::as_array)
            .map(|columns| columns.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default(),
    })
}

/// Per-minute steps, then distance in metres, then active energy in kilocalories (rounded half up).
pub fn motion_samples(motion: &MotionMinutes) -> Vec<Sample> {
    let steps = minute_samples(motion, &motion.steps, Measurement::StepCount);
    let distance = minute_samples(motion, &motion.distance, |meters| Measurement::Distance {
        meters,
    });
    let energy = minute_samples(motion, &motion.calories, |calories| {
        Measurement::ActiveEnergy {
            kilocalories: kilocalories_from(calories),
        }
    });
    steps.chain(distance).chain(energy).collect()
}

fn minute_samples<'a>(
    motion: &'a MotionMinutes,
    values: &'a [u32],
    measurement: impl Fn(u32) -> Measurement + 'a,
) -> impl Iterator<Item = Sample> + 'a {
    (motion.first_minute.0..)
        .step_by(SECONDS_PER_MINUTE as usize)
        .zip(values)
        .map(move |(start, value)| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + SECONDS_PER_MINUTE),
            measurement: measurement(*value),
        })
}

fn kilocalories_from(calories: u32) -> u32 {
    let half = CALORIES_PER_KILOCALORIE / 2;
    calories.saturating_add(half) / CALORIES_PER_KILOCALORIE
}

/// Scores 1 to 100 as instant samples; 0 means no reading and larger scores are not a score.
pub fn stress_samples(records: &[TsdbRecord]) -> Result<Vec<Sample>, Error> {
    let mut samples = Vec::new();
    for record in records {
        let reading = decode_stress(record)?;
        if let Some(score) = scored(reading.score) {
            samples.push(instant(reading.at, Measurement::Stress { score }));
        }
    }
    Ok(samples)
}

fn scored(score: i64) -> Option<u8> {
    u8::try_from(score)
        .ok()
        .filter(|score| (LOWEST_STRESS_SCORE..=HIGHEST_STRESS_SCORE).contains(score))
}

/// Heart-rate records as instant samples.
pub fn heart_rate_samples(records: &[TsdbRecord]) -> Result<Vec<Sample>, Error> {
    records
        .iter()
        .map(|record| {
            let bpm = narrow(&record.value)?;
            Ok(instant(record.at, Measurement::HeartRate { bpm }))
        })
        .collect()
}

/// SpO2 records as instant samples.
pub fn spo2_samples(records: &[TsdbRecord]) -> Result<Vec<Sample>, Error> {
    records
        .iter()
        .map(|record| {
            let percent = narrow(&record.value)?;
            Ok(instant(
                record.at,
                Measurement::OxygenSaturation { percent },
            ))
        })
        .collect()
}

/// Each stage lasts until the next change, the last until the session ends.
pub fn sleep_samples(session: &SleepSession) -> Vec<Sample> {
    let ends = session
        .changes
        .iter()
        .skip(1)
        .map(|change| change.at)
        .chain([session.end]);
    session
        .changes
        .iter()
        .zip(ends)
        .filter(|(change, end)| *end > change.at)
        .map(|(change, end)| Sample {
            start: change.at,
            end,
            measurement: Measurement::Sleep(change.stage),
        })
        .collect()
}

fn instant(at: UnixSeconds, measurement: Measurement) -> Sample {
    Sample {
        start: at,
        end: at,
        measurement,
    }
}

fn narrow(value: &Value) -> Result<u8, Error> {
    value
        .as_u64()
        .and_then(|number| u8::try_from(number).ok())
        .ok_or(Error::MemberOutOfRange { name: "d" })
}

fn member(value: &Value, name: &'static str) -> Result<i64, Error> {
    value
        .get(name)
        .and_then(Value::as_i64)
        .ok_or(Error::MissingMember { name })
}

fn numbers(value: &Value, name: &'static str) -> Result<Vec<u32>, Error> {
    let Some(Value::Array(items)) = value.get(name) else {
        return Ok(Vec::new());
    };
    items
        .iter()
        .map(|item| {
            item.as_u64()
                .and_then(|number| u32::try_from(number).ok())
                .ok_or(Error::MemberOutOfRange { name })
        })
        .collect()
}

fn seconds(value: i64, name: &'static str) -> Result<UnixSeconds, Error> {
    u32::try_from(value)
        .map(UnixSeconds)
        .map_err(|_| Error::MemberOutOfRange { name })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const AT_08_00: UnixSeconds = UnixSeconds(1_795_939_200);

    fn reply(records: Vec<Ubjson>, has_more: bool) -> Vec<u8> {
        encode_ubjson(&Ubjson::object(vec![
            ("result", Ubjson::Integer(0)),
            ("buf_is_full", Ubjson::Bool(has_more)),
            ("count", Ubjson::Integer(records.len() as i64)),
            ("records", Ubjson::Array(records)),
        ]))
    }

    fn record(at: i64, d: Ubjson) -> Ubjson {
        Ubjson::object(vec![("ts", Ubjson::Integer(at)), ("d", d)])
    }

    fn sleep_session() -> TsdbRecord {
        TsdbRecord {
            at: AT_08_00,
            value: json!({
                "type": 0, "awake": 10, "eye_move": 60, "light_sleep": 200, "deep_sleep": 90,
                "score": 81, "enter_sleep_stamp": 1_795_900_000, "exit_sleep_stamp": 1_795_903_600,
                "states": [
                    {"timestamp": 1_795_900_000, "value": 2},
                    {"timestamp": 1_795_901_800, "value": 3}
                ]
            }),
        }
    }

    #[test]
    fn counts_records_with_the_series_path_and_range() {
        let request = tsdb_count_request(0x09, TimeSeries::Stress, UnixSeconds(1), UnixSeconds(2));

        assert_eq!(
            decode_ubjson(&request[5 + QUERY_COUNT.len() + 2..]),
            Ok(Ubjson::object(vec![
                (
                    "path",
                    Ubjson::String("/data/share/system/activity_stress".to_owned())
                ),
                ("from", Ubjson::Integer(1)),
                ("to", Ubjson::Integer(2)),
            ]))
        );
    }

    #[test]
    fn queries_all_records_with_count_minus_one() {
        let query = TsdbQuery {
            series: TimeSeries::HeartRate,
            from: UnixSeconds(1),
            to: UnixSeconds(2),
            index: 30,
            count: None,
        };
        let request = tsdb_query_request(0x0A, query, "e1");
        let input = decode_ubjson(&request[5 + QUERY.len() + 2..]).expect("valid UBJSON");

        assert_eq!(
            (
                input.get("path").and_then(Ubjson::as_str),
                input.get("index").and_then(Ubjson::as_i64),
                input.get("count").and_then(Ubjson::as_i64),
                input.get("_eventId").and_then(Ubjson::as_str),
                input.get("_module").and_then(Ubjson::as_str),
            ),
            (
                Some("/data/share/system/activity_heartRate"),
                Some(30),
                Some(-1),
                Some("e1"),
                Some("tsdb_query")
            )
        );
    }

    #[test]
    fn names_every_series_path() {
        let paths = [
            TimeSeries::Motion,
            TimeSeries::Spo2,
            TimeSeries::Sleep,
            TimeSeries::SportsRecord,
            TimeSeries::SportsGraph,
        ]
        .map(TimeSeries::path);

        assert_eq!(
            paths,
            [
                "/data/share/system/activity_motion",
                "/data/share/system/activity_spo2",
                "/data/share/system/activity_sleep",
                "/data/share/system/sports_record",
                "/data/share/system/sports_graph"
            ]
        );
    }

    #[test]
    fn decodes_the_record_count() {
        let output = encode_ubjson(&Ubjson::object(vec![
            ("result", Ubjson::Integer(0)),
            ("count", Ubjson::Integer(42)),
        ]));

        assert_eq!(decode_tsdb_count(&output), Ok(Some(42)));
    }

    #[test]
    fn reads_a_missing_file_as_no_count() {
        let output = encode_ubjson(&Ubjson::object(vec![("result", Ubjson::Integer(-2))]));

        assert_eq!(decode_tsdb_count(&output), Ok(None));
    }

    #[test]
    fn rejects_a_negative_count() {
        let output = encode_ubjson(&Ubjson::object(vec![
            ("result", Ubjson::Integer(0)),
            ("count", Ubjson::Integer(-1)),
        ]));

        assert_eq!(
            decode_tsdb_count(&output),
            Err(Error::MemberOutOfRange { name: "count" })
        );
    }

    #[test]
    fn decodes_number_and_json_text_records() {
        let output = reply(
            vec![
                record(1_795_939_200, Ubjson::Integer(72)),
                record(1_795_939_260, Ubjson::String(r#"{"score": 40}"#.to_owned())),
            ],
            true,
        );

        assert_eq!(
            decode_tsdb_page(&output),
            Ok(Some(TsdbPage {
                records: vec![
                    TsdbRecord {
                        at: AT_08_00,
                        value: json!(72)
                    },
                    TsdbRecord {
                        at: UnixSeconds(1_795_939_260),
                        value: json!({"score": 40})
                    },
                ],
                has_more: true
            }))
        );
    }

    #[test]
    fn rejects_a_record_without_its_time() {
        let output = reply(vec![Ubjson::object(vec![("d", Ubjson::Integer(1))])], false);

        assert_eq!(
            decode_tsdb_page(&output),
            Err(Error::MissingMember { name: "ts" })
        );
    }

    #[test]
    fn rejects_a_record_without_its_value() {
        let output = reply(
            vec![Ubjson::object(vec![("ts", Ubjson::Integer(1))])],
            false,
        );

        assert_eq!(
            decode_tsdb_page(&output),
            Err(Error::MissingMember { name: "d" })
        );
    }

    #[test]
    fn reads_a_missing_file_as_no_page() {
        let output = encode_ubjson(&Ubjson::object(vec![("result", Ubjson::Integer(1))]));

        assert_eq!(decode_tsdb_page(&output), Ok(None));
    }

    #[test]
    fn starts_motion_minutes_at_the_documented_minute() {
        let motion = TsdbRecord {
            at: AT_08_00,
            value: json!({"sT": 1_795_939_230, "sL": [10, 0], "cL": [500, 0], "dL": [8, 0]}),
        };

        assert_eq!(
            decode_motion(&motion),
            Ok(MotionMinutes {
                first_minute: UnixSeconds(1_795_939_140),
                steps: vec![10, 0],
                calories: vec![500, 0],
                distance: vec![8, 0]
            })
        );
    }

    #[test]
    fn rejects_motion_without_its_start() {
        let motion = TsdbRecord {
            at: AT_08_00,
            value: json!({"sL": [1]}),
        };

        assert_eq!(
            decode_motion(&motion),
            Err(Error::MissingMember { name: "sT" })
        );
    }

    #[test]
    fn rejects_a_negative_minute_value() {
        let motion = TsdbRecord {
            at: AT_08_00,
            value: json!({"sT": 1_795_939_230, "sL": [-1]}),
        };

        assert_eq!(
            decode_motion(&motion),
            Err(Error::MemberOutOfRange { name: "sL" })
        );
    }

    #[test]
    fn turns_motion_minutes_into_step_samples() {
        let motion = MotionMinutes {
            first_minute: AT_08_00,
            steps: vec![10, 12],
            calories: vec![],
            distance: vec![],
        };

        assert_eq!(
            motion_samples(&motion)[1],
            Sample {
                start: UnixSeconds(1_795_939_260),
                end: UnixSeconds(1_795_939_320),
                measurement: Measurement::StepCount(12)
            }
        );
    }

    fn motion_of(calories: Vec<u32>, distance: Vec<u32>) -> MotionMinutes {
        MotionMinutes {
            first_minute: AT_08_00,
            steps: vec![10],
            calories,
            distance,
        }
    }

    fn measurements(samples: Vec<Sample>) -> Vec<Measurement> {
        samples
            .into_iter()
            .map(|sample| sample.measurement)
            .collect()
    }

    #[test]
    fn turns_motion_distance_into_meter_samples() {
        let samples = motion_samples(&motion_of(vec![], vec![8, 0]));

        assert_eq!(
            samples[1],
            Sample {
                start: AT_08_00,
                end: UnixSeconds(AT_08_00.0 + 60),
                measurement: Measurement::Distance { meters: 8 }
            }
        );
    }

    #[test]
    fn turns_motion_calories_into_kilocalories_rounded_half_up() {
        let samples = motion_samples(&motion_of(vec![499, 500, 1_499, 1_500], vec![]));

        assert_eq!(
            measurements(samples)[1..],
            [
                Measurement::ActiveEnergy { kilocalories: 0 },
                Measurement::ActiveEnergy { kilocalories: 1 },
                Measurement::ActiveEnergy { kilocalories: 1 },
                Measurement::ActiveEnergy { kilocalories: 2 },
            ]
        );
    }

    #[test]
    fn keeps_the_largest_calorie_count_from_overflowing() {
        let samples = motion_samples(&motion_of(vec![u32::MAX], vec![]));

        assert_eq!(
            samples[1].measurement,
            Measurement::ActiveEnergy {
                kilocalories: 4_294_967
            }
        );
    }

    fn stress_record(score: i64) -> TsdbRecord {
        TsdbRecord {
            at: AT_08_00,
            value: json!({"score": score, "measureType": 1}),
        }
    }

    #[test]
    fn turns_stress_scores_into_instant_samples() {
        assert_eq!(
            stress_samples(&[stress_record(40)]),
            Ok(vec![Sample {
                start: AT_08_00,
                end: AT_08_00,
                measurement: Measurement::Stress { score: 40 }
            }])
        );
    }

    #[test]
    fn skips_a_stress_score_of_zero_which_means_no_reading() {
        assert_eq!(stress_samples(&[stress_record(0)]), Ok(vec![]));
    }

    #[test]
    fn skips_a_stress_score_above_one_hundred() {
        assert_eq!(stress_samples(&[stress_record(101)]), Ok(vec![]));
    }

    #[test]
    fn keeps_a_stress_score_of_exactly_one_hundred() {
        assert_eq!(
            measurements(stress_samples(&[stress_record(100)]).unwrap_or_default()),
            vec![Measurement::Stress { score: 100 }]
        );
    }

    #[test]
    fn decodes_a_stress_reading() {
        let stress = TsdbRecord {
            at: AT_08_00,
            value: json!({"score": 40, "measureType": 1}),
        };

        assert_eq!(
            decode_stress(&stress),
            Ok(StressReading {
                at: AT_08_00,
                score: 40,
                measure_type: Some(1)
            })
        );
    }

    #[test]
    fn decodes_a_sleep_session_and_its_stage_changes() {
        assert_eq!(
            decode_sleep(&sleep_session()),
            Ok(SleepSession {
                kind: 0,
                start: UnixSeconds(1_795_900_000),
                end: UnixSeconds(1_795_903_600),
                awake_minutes: Some(10),
                rem_minutes: Some(60),
                light_minutes: Some(200),
                deep_minutes: Some(90),
                score: Some(81),
                changes: vec![
                    SleepChange {
                        at: UnixSeconds(1_795_900_000),
                        stage: SleepStage::Light
                    },
                    SleepChange {
                        at: UnixSeconds(1_795_901_800),
                        stage: SleepStage::Deep
                    },
                ]
            })
        );
    }

    #[test]
    fn maps_every_documented_sleep_value() {
        let stages: Vec<_> = [0, 1, 4]
            .into_iter()
            .map(|value| sleep_change(&json!({"timestamp": 1, "value": value})).map(|c| c.stage))
            .collect();

        assert_eq!(
            stages,
            vec![
                Ok(SleepStage::Awake),
                Ok(SleepStage::Rem),
                Ok(SleepStage::Unknown(4))
            ]
        );
    }

    #[test]
    fn ends_each_sleep_stage_at_the_next_and_the_last_at_wake() {
        let session = decode_sleep(&sleep_session()).expect("valid session");

        assert_eq!(
            sleep_samples(&session),
            vec![
                Sample {
                    start: UnixSeconds(1_795_900_000),
                    end: UnixSeconds(1_795_901_800),
                    measurement: Measurement::Sleep(SleepStage::Light)
                },
                Sample {
                    start: UnixSeconds(1_795_901_800),
                    end: UnixSeconds(1_795_903_600),
                    measurement: Measurement::Sleep(SleepStage::Deep)
                },
            ]
        );
    }

    #[test]
    fn decodes_a_workout_summary() {
        let workout = TsdbRecord {
            at: AT_08_00,
            value: json!({
                "recordId": 7, "workoutType": 2, "startTime": 1_795_939_200,
                "endTime": 1_795_941_000, "step": 3_000, "calorie": 150, "distance": 2_400,
                "avgHeart": 128, "hrABSMaxPeak": 160, "hrABSMinPeak": 90,
                "highestBloodOxygen": 99, "lowestBloodOxygen": 95, "graphId": [4, 0]
            }),
        };

        assert_eq!(
            decode_workout(&workout),
            Ok(WorkoutSummary {
                record_id: 7,
                workout_type: Some(2),
                start: AT_08_00,
                end: UnixSeconds(1_795_941_000),
                steps: Some(3_000),
                calories: Some(150),
                distance: Some(2_400),
                average_heart_rate: Some(128),
                maximum_heart_rate: Some(160),
                minimum_heart_rate: Some(90),
                highest_spo2: Some(99),
                lowest_spo2: Some(95),
                graph_columns: vec![4, 0]
            })
        );
    }

    #[test]
    fn turns_heart_rate_records_into_instant_samples() {
        let records = [TsdbRecord {
            at: AT_08_00,
            value: json!(72),
        }];

        assert_eq!(
            heart_rate_samples(&records),
            Ok(vec![Sample {
                start: AT_08_00,
                end: AT_08_00,
                measurement: Measurement::HeartRate { bpm: 72 }
            }])
        );
    }

    #[test]
    fn turns_spo2_records_into_instant_samples() {
        let records = [TsdbRecord {
            at: AT_08_00,
            value: json!(97),
        }];

        assert_eq!(
            spo2_samples(&records),
            Ok(vec![Sample {
                start: AT_08_00,
                end: AT_08_00,
                measurement: Measurement::OxygenSaturation { percent: 97 }
            }])
        );
    }

    #[test]
    fn rejects_a_heart_rate_above_255() {
        let records = [TsdbRecord {
            at: AT_08_00,
            value: json!(300),
        }];

        assert_eq!(
            heart_rate_samples(&records),
            Err(Error::MemberOutOfRange { name: "d" })
        );
    }
}
