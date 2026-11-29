use super::Error;
use super::history::{decode_time, number};
use super::sewear::{nested, reply_fields};
use crate::protobuf::{Field, decode_fields, find_all_bytes, find_bytes};
use crate::readings::{Measurement, Sample, SleepStage};
use crate::time::{LocalDateTime, UnixSeconds};

const REQUEST_FITNESS_RECORD: u64 = 0x71;
const FITNESS_FIELD: u32 = 9;
const DAILY_FIELD: u32 = 4;
const SLEEP_FIELD: u32 = 5;
const CONTINUOUS_HEART_RATE_FIELD: u32 = 6;
const RECORD_ID_FIELD: u32 = 1;
const RECORD_TIME_FIELD: u32 = 1;
const SLOT_LENGTH_FIELD: u32 = 2;
const STEPS_FIELD: u32 = 3;
const DISTANCE_FIELD: u32 = 5;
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
const SERIES_VALUE_LENGTH: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FitnessRecord {
    Daily(DailyActivity),
    Sleep(SleepSession),
    ContinuousHeartRate(HeartRateDay),
}

/// Per-slot activity for one day. The vendor does not document the slot length, distance or calorie units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyActivity {
    pub recorded_at: LocalDateTime,
    pub slot_length: u32,
    pub steps: Vec<u16>,
    pub distance: Vec<u16>,
    pub calories: Vec<u16>,
    pub total_steps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepSession {
    pub starts_at: UnixSeconds,
    pub ends_at: UnixSeconds,
    pub stages: Vec<SleepSpan>,
}

impl SleepSession {
    /// Each span runs until the next one starts, and the last until the session ends.
    pub fn samples(&self) -> Vec<Sample> {
        let ends = self
            .stages
            .iter()
            .skip(1)
            .map(|span| span.starts_at)
            .chain(std::iter::once(self.ends_at));
        self.stages
            .iter()
            .zip(ends)
            .map(|(span, end)| Sample {
                start: span.starts_at,
                end,
                measurement: Measurement::Sleep(span.stage),
            })
            .collect()
    }
}

/// The vendor does not document the unit of `duration`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSpan {
    pub starts_at: UnixSeconds,
    pub duration: u32,
    pub stage: SleepStage,
}

/// One heart rate per slot for one day; a zero byte is a slot without a reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateDay {
    pub recorded_at: LocalDateTime,
    pub slot_length: u32,
    pub bpm: Vec<u8>,
    pub resting_bpm: u8,
}

/// Decodes the reply to a record request; the payload field present decides the record type.
pub fn decode_fitness_record(sewear: &[u8]) -> Result<FitnessRecord, Error> {
    let fields = reply_fields(sewear, REQUEST_FITNESS_RECORD)?;
    let fitness = nested(&fields, FITNESS_FIELD, "fitness")?;
    if let Some(bytes) = find_bytes(&fitness, DAILY_FIELD) {
        return daily_activity(&decode_fields(bytes)?).map(FitnessRecord::Daily);
    }
    if let Some(bytes) = find_bytes(&fitness, SLEEP_FIELD) {
        return sleep_session(&decode_fields(bytes)?).map(FitnessRecord::Sleep);
    }
    if let Some(bytes) = find_bytes(&fitness, CONTINUOUS_HEART_RATE_FIELD) {
        return heart_rate_day(&decode_fields(bytes)?).map(FitnessRecord::ContinuousHeartRate);
    }
    Err(Error::UnsupportedRecord)
}

fn daily_activity(fields: &[Field<'_>]) -> Result<DailyActivity, Error> {
    Ok(DailyActivity {
        recorded_at: record_time(fields)?,
        slot_length: number(fields, SLOT_LENGTH_FIELD, "steps_frequency")?,
        steps: big_endian_series(fields, STEPS_FIELD, "steps_data")?,
        distance: big_endian_series(fields, DISTANCE_FIELD, "distance_data")?,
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
    Ok(HeartRateDay {
        recorded_at: record_time(fields)?,
        slot_length: number(fields, SLOT_LENGTH_FIELD, "continuous_heart_rate_frequency")?,
        bpm: find_bytes(fields, HEART_RATE_FIELD)
            .unwrap_or_default()
            .to_vec(),
        resting_bpm: number(fields, RESTING_HEART_RATE_FIELD, "resting_heart_rate_value")?,
    })
}

fn record_time(fields: &[Field<'_>]) -> Result<LocalDateTime, Error> {
    let record_id = nested(fields, RECORD_ID_FIELD, "fitness_type_id")?;
    decode_time(&nested(&record_id, RECORD_TIME_FIELD, "time")?)
}

fn big_endian_series(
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
            0x08, 0x71, 0x4A, 0x23, 0x22, 0x21, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0x0F, 0x1A, 0x04, 0x00, 0x64, 0x00, 0x0A, 0x2A, 0x04, 0x00,
            0x50, 0x00, 0x08, 0x3A, 0x04, 0x00, 0x05, 0x00, 0x01, 0x48, 0x6E,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::Daily(DailyActivity {
                recorded_at: NOVEMBER_29_2026,
                slot_length: 15,
                steps: vec![100, 10],
                distance: vec![80, 8],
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
    fn ends_each_sleep_span_where_the_next_begins_and_the_last_at_the_session_end() {
        let session = SleepSession {
            starts_at: UnixSeconds(1_795_900_000),
            ends_at: UnixSeconds(1_795_926_000),
            stages: vec![
                SleepSpan {
                    starts_at: UnixSeconds(1_795_900_000),
                    duration: 60,
                    stage: SleepStage::Light,
                },
                SleepSpan {
                    starts_at: UnixSeconds(1_795_903_600),
                    duration: 30,
                    stage: SleepStage::Deep,
                },
            ],
        };

        assert_eq!(
            session.samples(),
            vec![
                Sample {
                    start: UnixSeconds(1_795_900_000),
                    end: UnixSeconds(1_795_903_600),
                    measurement: Measurement::Sleep(SleepStage::Light),
                },
                Sample {
                    start: UnixSeconds(1_795_903_600),
                    end: UnixSeconds(1_795_926_000),
                    measurement: Measurement::Sleep(SleepStage::Deep),
                },
            ]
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
                slot_length: 5,
                bpm: vec![72, 75, 0],
                resting_bpm: 58,
            }))
        );
    }

    #[test]
    fn rejects_a_record_type_not_yet_decoded() {
        assert_eq!(
            decode_fitness_record(&[0x08, 0x71, 0x4A, 0x02, 0x3A, 0x00]),
            Err(Error::UnsupportedRecord)
        );
    }

    #[test]
    fn rejects_a_series_that_splits_a_value() {
        let reply = [
            0x08, 0x71, 0x4A, 0x12, 0x22, 0x10, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x1A, 0x03, 0x00, 0x64, 0x00,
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
    fn rejects_a_record_reply_without_fitness_data() {
        assert_eq!(
            decode_fitness_record(&[0x08, 0x71]),
            Err(Error::MissingField { field: "fitness" })
        );
    }
}
