use super::Error;
use super::ecg::{EcgUploadReply, ecg_upload_reply};
use super::sewear::reply_fields;
use super::vitals::{
    ContinuousSpo2Day, RespiratoryRateDay, SleepHrv, SpotMeasurement, StressDay, TemperatureDay,
    continuous_spo2, respiratory_rate_day, sleep_hrv, slot_seconds, spot_measurements, stress_day,
    temperature_day,
};
use crate::protobuf::{Field, decode_fields, find_all_bytes, find_bytes};
use crate::readings::SleepStage;
use crate::time::{LocalDateTime, UnixSeconds};
use crate::zh_common::{SleepSession, SleepSpan, decode_time, nested, number};

const REQUEST_FITNESS_RECORD: u64 = 0x71;
const FITNESS_FIELD: u32 = 9;
const DAILY_FIELD: u32 = 4;
const SLEEP_FIELD: u32 = 5;
const CONTINUOUS_HEART_RATE_FIELD: u32 = 6;
const OFFLINE_HEART_RATE_FIELD: u32 = 7;
const CONTINUOUS_SPO2_FIELD: u32 = 8;
const OFFLINE_SPO2_FIELD: u32 = 9;
const CONTINUOUS_STRESS_FIELD: u32 = 10;
const OFFLINE_STRESS_FIELD: u32 = 11;
const CONTINUOUS_TEMPERATURE_FIELD: u32 = 12;
const OFFLINE_TEMPERATURE_FIELD: u32 = 13;
const OFFLINE_ECG_FIELD: u32 = 16;
const RESPIRATORY_RATE_FIELD: u32 = 23;
const SLEEP_HRV_FIELD: u32 = 31;
const RECORD_ID_FIELD: u32 = 1;
const RECORD_TIME_FIELD: u32 = 1;
const SLOT_LENGTH_FIELD: u32 = 2;
const STEPS_FIELD: u32 = 3;
const DISTANCE_SLOT_LENGTH_FIELD: u32 = 4;
const DISTANCE_FIELD: u32 = 5;
const CALORIE_SLOT_LENGTH_FIELD: u32 = 6;
const CALORIES_FIELD: u32 = 7;
const TOTAL_STEPS_FIELD: u32 = 9;
const SLEEP_START_FIELD: u32 = 2;
const SLEEP_END_FIELD: u32 = 3;
const SLEEP_SPANS_FIELD: u32 = 14;
const SPAN_ENTRY_FIELD: u32 = 1;
const SPAN_START_FIELD: u32 = 1;
const SPAN_DURATION_FIELD: u32 = 2;
const SPAN_STAGE_FIELD: u32 = 3;
const HEART_RATE_FIELD: u32 = 3;
const RESTING_HEART_RATE_FIELD: u32 = 6;
const HEART_RATE_FREQUENCY_VERSION_FIELD: u32 = 9;
const SERIES_VALUE_LENGTH: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FitnessRecord {
    Daily(DailyActivity),
    Sleep(SleepSession),
    ContinuousHeartRate(HeartRateDay),
    OfflineHeartRate(Vec<SpotMeasurement>),
    ContinuousSpo2(ContinuousSpo2Day),
    OfflineSpo2(Vec<SpotMeasurement>),
    ContinuousStress(StressDay),
    OfflineStress(Vec<SpotMeasurement>),
    ContinuousTemperature(TemperatureDay),
    OfflineTemperature(Vec<SpotMeasurement>),
    /// One reply of a stored ECG, which arrives over several.
    OfflineEcg(EcgUploadReply),
    RespiratoryRate(RespiratoryRateDay),
    SleepHrv(SleepHrv),
}

type RecordDecoder = fn(&[Field<'_>]) -> Result<FitnessRecord, Error>;

/// The payload field present in `SEFitness` decides the record type.
const RECORD_DECODERS: [(u32, RecordDecoder); 13] = [
    (DAILY_FIELD, |fields| {
        daily_activity(fields).map(FitnessRecord::Daily)
    }),
    (SLEEP_FIELD, |fields| {
        sleep_session(fields).map(FitnessRecord::Sleep)
    }),
    (CONTINUOUS_HEART_RATE_FIELD, |fields| {
        heart_rate_day(fields).map(FitnessRecord::ContinuousHeartRate)
    }),
    (OFFLINE_HEART_RATE_FIELD, |fields| {
        spot_measurements(fields).map(FitnessRecord::OfflineHeartRate)
    }),
    (CONTINUOUS_SPO2_FIELD, |fields| {
        continuous_spo2(fields).map(FitnessRecord::ContinuousSpo2)
    }),
    (OFFLINE_SPO2_FIELD, |fields| {
        spot_measurements(fields).map(FitnessRecord::OfflineSpo2)
    }),
    (CONTINUOUS_STRESS_FIELD, |fields| {
        stress_day(fields).map(FitnessRecord::ContinuousStress)
    }),
    (OFFLINE_STRESS_FIELD, |fields| {
        spot_measurements(fields).map(FitnessRecord::OfflineStress)
    }),
    (CONTINUOUS_TEMPERATURE_FIELD, |fields| {
        temperature_day(fields).map(FitnessRecord::ContinuousTemperature)
    }),
    (OFFLINE_TEMPERATURE_FIELD, |fields| {
        spot_measurements(fields).map(FitnessRecord::OfflineTemperature)
    }),
    (OFFLINE_ECG_FIELD, |fields| {
        ecg_upload_reply(fields).map(FitnessRecord::OfflineEcg)
    }),
    (RESPIRATORY_RATE_FIELD, |fields| {
        respiratory_rate_day(fields).map(FitnessRecord::RespiratoryRate)
    }),
    (SLEEP_HRV_FIELD, |fields| {
        Ok(FitnessRecord::SleepHrv(sleep_hrv(fields)))
    }),
];

/// Per-slot activity for the record date, each series from local midnight in slots of its own length in minutes:
/// steps, distance in metres and energy in kilocalories. A length of 0 means the record gave none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyActivity {
    pub recorded_at: LocalDateTime,
    pub slot_length: u32,
    pub steps: Vec<u16>,
    pub distance_slot_length: u32,
    pub distance: Vec<u16>,
    pub calorie_slot_length: u32,
    pub calories: Vec<u16>,
    pub total_steps: u32,
}

/// One heart rate per slot of `slot_seconds` from local midnight of the record date; 0 and 255 mean no reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateDay {
    pub recorded_at: LocalDateTime,
    pub slot_seconds: u32,
    pub bpm: Vec<u8>,
    pub resting_bpm: u8,
}

/// Decodes the reply to a record request; the payload field present decides the record type.
pub fn decode_fitness_record(sewear: &[u8]) -> Result<FitnessRecord, Error> {
    let fields = reply_fields(sewear, REQUEST_FITNESS_RECORD)?;
    let fitness = nested(&fields, FITNESS_FIELD, "fitness")?;
    for (field, decode) in RECORD_DECODERS {
        if let Some(bytes) = find_bytes(&fitness, field) {
            return decode(&decode_fields(bytes)?);
        }
    }
    Err(Error::UnsupportedRecord)
}

fn daily_activity(fields: &[Field<'_>]) -> Result<DailyActivity, Error> {
    Ok(DailyActivity {
        recorded_at: record_time(fields)?,
        slot_length: slot_length(fields, "steps_frequency")?,
        steps: big_endian_series(fields, STEPS_FIELD, "steps_data")?,
        distance_slot_length: number(fields, DISTANCE_SLOT_LENGTH_FIELD, "distance_frequency")?,
        distance: big_endian_series(fields, DISTANCE_FIELD, "distance_data")?,
        calorie_slot_length: number(fields, CALORIE_SLOT_LENGTH_FIELD, "calorie_frequency")?,
        calories: big_endian_series(fields, CALORIES_FIELD, "calorie_data")?,
        total_steps: number(fields, TOTAL_STEPS_FIELD, "today_steps_data")?,
    })
}

fn sleep_session(fields: &[Field<'_>]) -> Result<SleepSession, Error> {
    let spans = match find_bytes(fields, SLEEP_SPANS_FIELD) {
        Some(bytes) => find_all_bytes(&decode_fields(bytes)?, SPAN_ENTRY_FIELD)
            .into_iter()
            .map(sleep_span)
            .collect::<Result<_, _>>()?,
        None => Vec::new(),
    };
    Ok(SleepSession {
        starts_at: UnixSeconds(number(fields, SLEEP_START_FIELD, "start_sleep_timestamp")?),
        ends_at: UnixSeconds(number(fields, SLEEP_END_FIELD, "end_sleep_timestamp")?),
        stages: spans,
    })
}

fn sleep_span(bytes: &[u8]) -> Result<SleepSpan, Error> {
    let fields = decode_fields(bytes)?;
    Ok(SleepSpan {
        starts_at: UnixSeconds(number(&fields, SPAN_START_FIELD, "start_timestamp")?),
        duration: number(&fields, SPAN_DURATION_FIELD, "sleep_duration")?,
        stage: SleepStage::from(number::<u8>(
            &fields,
            SPAN_STAGE_FIELD,
            "sleep_distribution_type",
        )?),
    })
}

fn heart_rate_day(fields: &[Field<'_>]) -> Result<HeartRateDay, Error> {
    let frequency = slot_length(fields, "continuous_heart_rate_frequency")?;
    let version = number(
        fields,
        HEART_RATE_FREQUENCY_VERSION_FIELD,
        "frequency_version",
    )?;
    Ok(HeartRateDay {
        recorded_at: record_time(fields)?,
        slot_seconds: slot_seconds(frequency, version),
        bpm: find_bytes(fields, HEART_RATE_FIELD)
            .unwrap_or_default()
            .to_vec(),
        resting_bpm: number(fields, RESTING_HEART_RATE_FIELD, "resting_heart_rate_value")?,
    })
}

/// The minutes per slot of an all-day record; a slot of no length would stack every reading at midnight.
pub(super) fn slot_length(fields: &[Field<'_>], name: &'static str) -> Result<u32, Error> {
    match number(fields, SLOT_LENGTH_FIELD, name)? {
        0 => Err(Error::ValueOutOfRange {
            field: name,
            value: 0,
        }),
        minutes => Ok(minutes),
    }
}

pub(super) fn record_time(fields: &[Field<'_>]) -> Result<LocalDateTime, Error> {
    let record_id = nested(fields, RECORD_ID_FIELD, "fitness_type_id")?;
    Ok(decode_time(&nested(
        &record_id,
        RECORD_TIME_FIELD,
        "time",
    )?)?)
}

pub(super) fn big_endian_series(
    fields: &[Field<'_>],
    number: u32,
    name: &'static str,
) -> Result<Vec<u16>, Error> {
    let bytes = find_bytes(fields, number).unwrap_or_default();
    if !bytes.len().is_multiple_of(SERIES_VALUE_LENGTH) {
        return Err(Error::OddSeriesLength {
            field: name,
            length: bytes.len(),
        });
    }
    let (values, _) = bytes.as_chunks::<SERIES_VALUE_LENGTH>();
    Ok(values
        .iter()
        .map(|value| u16::from_be_bytes(*value))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zh_apricot::RespiratoryRateDay;

    const NOVEMBER_29_2026: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 0,
        minute: 0,
        second: 0,
    };

    #[test]
    fn decodes_a_daily_record_as_big_endian_slot_series() {
        let reply = [
            0x08, 0x71, 0x4A, 0x27, 0x22, 0x25, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0x0F, 0x1A, 0x04, 0x00, 0x64, 0x00, 0x0A, 0x20, 0x1E, 0x2A,
            0x04, 0x00, 0x50, 0x00, 0x08, 0x30, 0x78, 0x3A, 0x04, 0x00, 0x05, 0x00, 0x01, 0x48,
            0x6E,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::Daily(DailyActivity {
                recorded_at: NOVEMBER_29_2026,
                slot_length: 15,
                steps: vec![100, 10],
                distance_slot_length: 30,
                distance: vec![80, 8],
                calorie_slot_length: 120,
                calories: vec![5, 1],
                total_steps: 110,
            }))
        );
    }

    #[test]
    fn decodes_a_sleep_session_with_its_stage_spans() {
        let reply = [
            0x08, 0x71, 0x4A, 0x28, 0x2A, 0x26, 0x10, 0xE0, 0x84, 0xAD, 0xD8, 0x06, 0x18, 0xF0,
            0xCF, 0xAE, 0xD8, 0x06, 0x72, 0x18, 0x0A, 0x0A, 0x08, 0xE0, 0x84, 0xAD, 0xD8, 0x06,
            0x10, 0x3C, 0x18, 0x01, 0x0A, 0x0A, 0x08, 0xF0, 0xA0, 0xAD, 0xD8, 0x06, 0x10, 0x1E,
            0x18, 0x02,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::Sleep(SleepSession {
                starts_at: UnixSeconds(1_795_900_000),
                ends_at: UnixSeconds(1_795_926_000),
                stages: vec![
                    SleepSpan {
                        starts_at: UnixSeconds(1_795_900_000),
                        duration: 60,
                        stage: SleepStage::Light
                    },
                    SleepSpan {
                        starts_at: UnixSeconds(1_795_903_600),
                        duration: 30,
                        stage: SleepStage::Deep
                    },
                ],
            }))
        );
    }

    #[test]
    fn decodes_a_day_of_continuous_heart_rate() {
        let reply = [
            0x08, 0x71, 0x4A, 0x16, 0x32, 0x14, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0x05, 0x1A, 0x03, 0x48, 0x4B, 0x00, 0x30, 0x3A,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::ContinuousHeartRate(HeartRateDay {
                recorded_at: NOVEMBER_29_2026,
                slot_seconds: 300,
                bpm: vec![72, 75, 0],
                resting_bpm: 58,
            }))
        );
    }

    fn heart_rate_slot_seconds(frequency_version: u8) -> u32 {
        let reply = [
            0x08,
            0x71,
            0x4A,
            0x18,
            0x32,
            0x16,
            0x0A,
            0x09,
            0x0A,
            0x07,
            0x08,
            0xEA,
            0x0F,
            0x10,
            0x0B,
            0x18,
            0x1D,
            0x10,
            0x05,
            0x1A,
            0x03,
            0x48,
            0x4B,
            0x00,
            0x30,
            0x3A,
            0x48,
            frequency_version,
        ];
        match decode_fitness_record(&reply) {
            Ok(FitnessRecord::ContinuousHeartRate(day)) => day.slot_seconds,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn reads_the_heart_rate_frequency_in_seconds_for_version_1() {
        assert_eq!(heart_rate_slot_seconds(1), 5);
    }

    #[test]
    fn reads_the_heart_rate_frequency_in_minutes_for_any_other_version() {
        assert_eq!(heart_rate_slot_seconds(2), 300);
    }

    #[test]
    fn decodes_a_day_of_ring_respiratory_rate_as_one_byte_per_slot() {
        let reply = [
            0x08, 0x71, 0x4A, 0x16, 0xBA, 0x01, 0x13, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F,
            0x10, 0x0B, 0x18, 0x1D, 0x12, 0x06, 0x03, 0x04, 0x3C, 0x3D, 0x00, 0x0E,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::RespiratoryRate(RespiratoryRateDay {
                recorded_at: NOVEMBER_29_2026,
                breaths_per_minute: vec![3, 4, 60, 61, 0, 14],
            }))
        );
    }

    #[test]
    fn decodes_stored_ecg_samples_as_signed_big_endian() {
        let reply = [
            0x08, 0x71, 0x4A, 0x0B, 0x82, 0x01, 0x08, 0x10, 0x02, 0x22, 0x04, 0x01, 0x02, 0xFF,
            0x38,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::OfflineEcg(EcgUploadReply::Samples(vec![
                258, -200
            ])))
        );
    }

    #[test]
    fn rejects_a_stored_ecg_reply_with_an_unknown_upload_command() {
        let reply = [0x08, 0x71, 0x4A, 0x05, 0x82, 0x01, 0x02, 0x10, 0x04];

        assert_eq!(
            decode_fitness_record(&reply),
            Err(Error::ValueOutOfRange {
                field: "ecg_command",
                value: 4
            })
        );
    }

    #[test]
    fn rejects_a_record_type_not_yet_decoded() {
        assert_eq!(
            decode_fitness_record(&[0x08, 0x71, 0x4A, 0x02, 0x72, 0x00]),
            Err(Error::UnsupportedRecord)
        );
    }

    #[test]
    fn rejects_a_series_that_splits_a_value() {
        let reply = [
            0x08, 0x71, 0x4A, 0x14, 0x22, 0x12, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0x0F, 0x1A, 0x03, 0x00, 0x64, 0x00,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Err(Error::OddSeriesLength {
                field: "steps_data",
                length: 3
            })
        );
    }

    #[test]
    fn rejects_an_all_day_record_with_slots_of_no_length() {
        let reply = [
            0x08, 0x71, 0x4A, 0x11, 0x22, 0x0F, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x1A, 0x02, 0x00, 0x64,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Err(Error::ValueOutOfRange {
                field: "steps_frequency",
                value: 0
            })
        );
    }

    #[test]
    fn rejects_a_record_reply_without_fitness_data() {
        assert_eq!(
            decode_fitness_record(&[0x08, 0x71]),
            Err(Error::MissingField { field: "fitness" })
        );
    }
}
