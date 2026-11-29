use super::clock::decode_time_zone;
use super::message::number;
use super::{Error, TimeZone};
use crate::protobuf::{Field, decode_fields, find_all_bytes, find_all_varints, find_bytes};
use crate::readings::SleepStage;
use crate::time::UnixSeconds;

const ACTIVITY_FIELD: u32 = 1;
const ACTIVITY_ZONE_FIELD: u32 = 1;
const ACTIVITY_TIMESTAMP_FIELD: u32 = 2;
const STEP_FIELD: u32 = 10;
const CALORIE_FIELD: u32 = 11;
const DISTANCE_FIELD: u32 = 12;
const HEART_RATE_FIELD: u32 = 13;
const BLOOD_OXYGEN_FIELD: u32 = 14;
const STRESS_FIELD: u32 = 15;
const ENERGY_FIELD: u32 = 16;
const SLEEP_FIELD: u32 = 17;
const TEMPERATURE_FIELD: u32 = 18;
const INTERVAL_FIELD: u32 = 1;
const SERIES_TOTAL_FIELD: u32 = 2;
const SERIES_ITEMS_FIELD: u32 = 3;
const MAX_FIELD: u32 = 2;
const MIN_FIELD: u32 = 3;
const AVG_FIELD: u32 = 4;
const READINGS_FIELD: u32 = 5;
const READING_OFFSET_FIELD: u32 = 1;
const READING_VALUE_FIELD: u32 = 2;
const READING_TYPE_FIELD: u32 = 3;
const REST_RATE_FIELD: u32 = 6;
const REST_OFFSET_FIELD: u32 = 7;
const LEVEL_RATIO_FIELD: u32 = 6;
const ENERGY_CHARGE_FIELD: u32 = 7;
const ENERGY_CONSUME_FIELD: u32 = 8;
const SLEEP_START_FIELD: u32 = 1;
const SLEEP_END_FIELD: u32 = 2;
const SLEEP_TOTAL_FIELD: u32 = 3;
const SLEEP_DEEP_FIELD: u32 = 4;
const SLEEP_LIGHT_FIELD: u32 = 5;
const SLEEP_WAKE_FIELD: u32 = 6;
const SLEEP_EYE_FIELD: u32 = 7;
const SLEEP_SEGMENTS_FIELD: u32 = 8;
const SEGMENT_DURATION_FIELD: u32 = 1;
const SEGMENT_STATE_FIELD: u32 = 2;

/// One activity of a HealthResult, fetched or pushed; `at` is the record date the vendor app files it under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    pub zone: TimeZone,
    pub at: UnixSeconds,
    pub data: ActivityData,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityData {
    Steps(Series),
    /// In cal, 1000 to a kcal; the facts do not say whether active or total energy.
    Calories(Series),
    /// Metres only by analogy with other stacks, as the facts infer.
    Distance(Series),
    HeartRate(HeartRate),
    BloodOxygen(Readings),
    Stress(Stress),
    Energy(Energy),
    Sleep(Sleep),
    Temperature(Temperature),
    /// A payload this decoder does not know.
    NotDecoded,
}

/// Per-interval amounts; the vendor app adds `3600 / interval` items to each hour of the record date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Series {
    pub interval_seconds: u32,
    pub total: u32,
    pub items: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub interval_seconds: u32,
    pub max: u32,
    pub min: u32,
    pub avg: u32,
}

/// `kind` is the item's type field, whose meaning the facts leave open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub offset_seconds: u32,
    pub value: u32,
    pub kind: u32,
}

/// Readings whose offsets count seconds into the day of the activity's timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readings {
    pub summary: Summary,
    pub items: Vec<Reading>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRate {
    pub readings: Readings,
    pub resting_bpm: u32,
    pub resting_offset_seconds: u32,
}

/// Stress has no unit in the facts; the vendor app ignores the level ratios.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stress {
    pub readings: Readings,
    pub level_ratios: Vec<u32>,
}

/// Its items and levels are left out: the facts do not give their field numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Energy {
    pub charge: u32,
    pub consume: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepDurations {
    pub total_seconds: u32,
    pub deep_seconds: u32,
    pub light_seconds: u32,
    pub awake_seconds: u32,
    pub rem_seconds: u32,
}

/// Segments follow each other from `start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSegment {
    pub duration_seconds: u32,
    pub stage: SleepStage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sleep {
    pub start: UnixSeconds,
    pub end: UnixSeconds,
    pub durations: SleepDurations,
    pub segments: Vec<SleepSegment>,
}

/// Raw values: the facts give neither the scale nor whether skin or body temperature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Temperature {
    pub summary: Summary,
    pub items: Vec<u32>,
}

/// The value of a FETCH_HEALTH_DATA response or a MONITOR_HEALTH_ACTIVITIES request.
pub fn decode_health_result(value: &[u8]) -> Result<Vec<Activity>, Error> {
    let fields = decode_fields(value)?;
    find_all_bytes(&fields, ACTIVITY_FIELD)
        .into_iter()
        .map(decode_activity)
        .collect()
}

fn decode_activity(bytes: &[u8]) -> Result<Activity, Error> {
    let fields = decode_fields(bytes)?;
    Ok(Activity {
        zone: decode_time_zone(find_bytes(&fields, ACTIVITY_ZONE_FIELD).unwrap_or_default())?,
        at: UnixSeconds(number(&fields, ACTIVITY_TIMESTAMP_FIELD, "timestamp")?),
        data: decode_payload(&fields)?,
    })
}

type PayloadDecoder = fn(&[Field<'_>]) -> Result<ActivityData, Error>;

const PAYLOAD_DECODERS: [(u32, PayloadDecoder); 9] = [
    (STEP_FIELD, |fields| {
        decode_series(fields).map(ActivityData::Steps)
    }),
    (CALORIE_FIELD, |fields| {
        decode_series(fields).map(ActivityData::Calories)
    }),
    (DISTANCE_FIELD, |fields| {
        decode_series(fields).map(ActivityData::Distance)
    }),
    (HEART_RATE_FIELD, |fields| {
        decode_heart_rate(fields).map(ActivityData::HeartRate)
    }),
    (BLOOD_OXYGEN_FIELD, |fields| {
        decode_readings(fields).map(ActivityData::BloodOxygen)
    }),
    (STRESS_FIELD, |fields| {
        decode_stress(fields).map(ActivityData::Stress)
    }),
    (ENERGY_FIELD, |fields| {
        decode_energy(fields).map(ActivityData::Energy)
    }),
    (SLEEP_FIELD, |fields| {
        decode_sleep(fields).map(ActivityData::Sleep)
    }),
    (TEMPERATURE_FIELD, |fields| {
        decode_temperature(fields).map(ActivityData::Temperature)
    }),
];

/// The payload is a oneof, so the first known field present is the one.
fn decode_payload(fields: &[Field<'_>]) -> Result<ActivityData, Error> {
    PAYLOAD_DECODERS
        .iter()
        .find_map(|&(number, decode)| {
            find_bytes(fields, number)
                .map(|bytes| -> Result<ActivityData, Error> { decode(&decode_fields(bytes)?) })
        })
        .unwrap_or(Ok(ActivityData::NotDecoded))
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

fn decode_energy(fields: &[Field<'_>]) -> Result<Energy, Error> {
    Ok(Energy {
        charge: number(fields, ENERGY_CHARGE_FIELD, "charge")?,
        consume: number(fields, ENERGY_CONSUME_FIELD, "consume")?,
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

/// 1 deep, 2 light, 3 awake and 4 eye movement, which the vendor app maps to REM.
fn sleep_stage(code: u8) -> SleepStage {
    match code {
        1 => SleepStage::Deep,
        2 => SleepStage::Light,
        3 => SleepStage::Awake,
        4 => SleepStage::Rem,
        other => SleepStage::Unknown(other),
    }
}

fn decode_temperature(fields: &[Field<'_>]) -> Result<Temperature, Error> {
    Ok(Temperature {
        summary: decode_summary(fields)?,
        items: numbers(fields, READINGS_FIELD, "items")?,
    })
}

fn numbers(fields: &[Field<'_>], field_number: u32, name: &'static str) -> Result<Vec<u32>, Error> {
    find_all_varints(fields, field_number)?
        .into_iter()
        .map(|value| {
            u32::try_from(value).map_err(|_| Error::ValueOutOfRange { field: name, value })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIDNIGHT_IN_INDIA: UnixSeconds = UnixSeconds(1_795_890_600);
    const STEPS: &str =
        "0a280a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd806520c08ac02109601180018641832";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn india() -> TimeZone {
        TimeZone {
            id: "Asia/Kolkata".to_string(),
            offset_seconds: 19_800,
            dst_savings_seconds: 0,
        }
    }

    fn only_data(value: &str) -> ActivityData {
        decode_health_result(&hex(value)).unwrap().remove(0).data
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

    #[test]
    fn decodes_an_activity_with_its_zone_and_record_date() {
        assert_eq!(
            decode_health_result(&hex(STEPS)),
            Ok(vec![Activity {
                zone: india(),
                at: MIDNIGHT_IN_INDIA,
                data: ActivityData::Steps(Series {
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
                "0a2b0a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8065a0f08901c10c0a9071a06e0d4",
                "03e0d403"
            )),
            ActivityData::Calories(Series {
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
                "0a280a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd806620c08901c10b81718e80718",
                "d00f"
            )),
            ActivityData::Distance(Series {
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
                "0a3e0a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8066a2208ac021078183c204b2a",
                "080880e101104818012a0808ace30110501801303a38c070"
            )),
            ActivityData::HeartRate(HeartRate {
                readings: Readings {
                    summary: summary(300, 120, 60, 75),
                    items: vec![reading(28_800, 72, 1), reading(29_100, 80, 1)],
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
                "0a2e0a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd806721208901c1063185f20612a",
                "0708901c10611800"
            )),
            ActivityData::BloodOxygen(Readings {
                summary: summary(3_600, 99, 95, 97),
                items: vec![reading(3_600, 97, 0)],
            })
        );
    }

    #[test]
    fn decodes_stress_readings_and_level_ratios() {
        assert_eq!(
            only_data(concat!(
                "0a350a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8067a1908880e103c181420282a",
                "0808a099021028180232040a141e28"
            )),
            ActivityData::Stress(Stress {
                readings: Readings {
                    summary: summary(1_800, 60, 20, 40),
                    items: vec![reading(36_000, 40, 2)],
                },
                level_ratios: vec![10, 20, 30, 40],
            })
        );
    }

    #[test]
    fn decodes_the_energy_charge_and_consumption() {
        assert_eq!(
            only_data("0a210a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd80682010438054003"),
            ActivityData::Energy(Energy {
                charge: 5,
                consume: 3,
            })
        );
    }

    #[test]
    fn decodes_sleep_durations_and_segments() {
        assert_eq!(
            only_data(concat!(
                "0a540a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8068a013708989facd80610c8f3",
                "acd80618b05420901c28901c30880e38880e420508901c1002420508901c1001420508880e100442",
                "0508880e1003"
            )),
            ActivityData::Sleep(Sleep {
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
                    SleepSegment {
                        duration_seconds: 3_600,
                        stage: SleepStage::Light,
                    },
                    SleepSegment {
                        duration_seconds: 3_600,
                        stage: SleepStage::Deep,
                    },
                    SleepSegment {
                        duration_seconds: 1_800,
                        stage: SleepStage::Rem,
                    },
                    SleepSegment {
                        duration_seconds: 1_800,
                        stage: SleepStage::Awake,
                    },
                ],
            })
        );
    }

    #[test]
    fn keeps_an_undocumented_sleep_state() {
        let data = only_data(concat!(
            "0a290a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8068a010c08989facd8064204083c10",
            "09"
        ));

        assert_eq!(
            data,
            ActivityData::Sleep(Sleep {
                start: UnixSeconds(1_795_887_000),
                end: UnixSeconds(0),
                durations: SleepDurations {
                    total_seconds: 0,
                    deep_seconds: 0,
                    light_seconds: 0,
                    awake_seconds: 0,
                    rem_seconds: 0,
                },
                segments: vec![SleepSegment {
                    duration_seconds: 60,
                    stage: SleepStage::Unknown(9),
                }],
            })
        );
    }

    #[test]
    fn rejects_a_sleep_state_beyond_a_byte() {
        assert_eq!(
            decode_health_result(&hex(
                "0a240a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8068a01074205083c10ac02"
            )),
            Err(Error::ValueOutOfRange {
                field: "state",
                value: 300
            })
        );
    }

    #[test]
    fn keeps_raw_packed_temperature_items() {
        assert_eq!(
            only_data(concat!(
                "0a2f0a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd80692011208d80410c21c18901c",
                "20a41c2a04901cc21c"
            )),
            ActivityData::Temperature(Temperature {
                summary: summary(600, 3_650, 3_600, 3_620),
                items: vec![3_600, 3_650],
            })
        );
    }

    #[test]
    fn leaves_an_unknown_payload_undecoded() {
        assert_eq!(
            only_data("0a1d0a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd8069a0100"),
            ActivityData::NotDecoded
        );
    }

    #[test]
    fn rejects_an_item_wider_than_32_bits() {
        let mut series = vec![0x1A, 0x05];
        series.extend([0x80, 0x80, 0x80, 0x80, 0x10]);
        let activity = [&[0x52, series.len() as u8][..], &series].concat();
        let result = [&[0x0A, activity.len() as u8][..], &activity].concat();

        assert_eq!(
            decode_health_result(&result),
            Err(Error::ValueOutOfRange {
                field: "items",
                value: 4_294_967_296
            })
        );
    }
}
