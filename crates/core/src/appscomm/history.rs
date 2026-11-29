use super::fields::{has_field, require_exact_length, require_length, u16_le, u32_le};
use super::{Error, Request, encode_frame};
use crate::readings::{Measurement, Sample, SleepStage, divide_rounding_half_up};
use crate::time::UnixSeconds;

const DATA_COUNTS: u8 = 0x52;
const SPORT_DATA: u8 = 0x54;
const SLEEP_DATA: u8 = 0x56;
const HEART_RATE_COUNT: u8 = 0x59;
const DELETE_HEART_RATE: u8 = 0x5A;
const HEART_RATE_DATA: u8 = 0x5B;
const STRESS_DATA: u8 = 0x5F;
const ALL_RECORDS: [u8; 1] = [0x00];
const VISION_ALL_RECORDS: [u8; 2] = [0x00, 0x00];
const HEART_RATE_RECORDS: u8 = 0x00;
const STRESS_RECORDS: u8 = 0x01;
const COUNT_LENGTH: usize = 2;
const RECORD_HEADER_LENGTH: usize = 6;
const SPORT_RECORD_LENGTH: usize = 18;
const SPORT_MINUTES_OFFSET: usize = 18;
const SPORT_HEART_RATE_OFFSET: usize = 22;
const SPORT_TYPE_OFFSET: usize = 23;
const SLEEP_RECORD_LENGTH: usize = 7;
const HEART_RATE_RECORD_LENGTH: usize = 7;
const STRESS_RECORD_LENGTH: usize = 10;
const STRESS_SPO2_OFFSET: usize = 10;
const NO_READING: u16 = 0;
const CALORIES_PER_KILOCALORIE: u32 = 1_000;

/// Stored record counts; older watches send only the first two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataCounts {
    pub sport: u16,
    pub sleep: u16,
    pub heart_rate: Option<u16>,
    pub mood: Option<u16>,
    pub blood_pressure: Option<u16>,
}

/// One activity record; calories are small calories, 1000 to the kcal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SportRecord {
    pub index: u16,
    pub at: UnixSeconds,
    pub steps: u32,
    pub calories: u32,
    pub distance_metres: u32,
    pub sport_minutes: Option<u32>,
    pub average_heart_rate: Option<u8>,
    pub sport_type: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepMark {
    Stage(SleepStage),
    Start,
    End,
}

/// A sleep change: the mark holds from `at` until the next record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepRecord {
    pub index: u16,
    pub at: UnixSeconds,
    pub mark: SleepMark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateCounts {
    pub heart_rate: u16,
    pub stress: Option<u16>,
}

/// An all-day average heart rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateRecord {
    pub index: u16,
    pub at: UnixSeconds,
    pub bpm: u8,
}

/// ColorFit Vision's stress record; fatigue and stress have no documented unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressRecord {
    pub index: u16,
    pub at: UnixSeconds,
    pub fatigue: u16,
    pub stress: Option<u16>,
    pub spo2_percent: Option<u8>,
}

pub fn data_counts_request() -> Vec<u8> {
    get(DATA_COUNTS, &ALL_RECORDS)
}

/// The watch answers with one frame per record until the stored count has arrived.
pub fn sport_records_request() -> Vec<u8> {
    get(SPORT_DATA, &VISION_ALL_RECORDS)
}

pub fn sleep_records_request() -> Vec<u8> {
    get(SLEEP_DATA, &ALL_RECORDS)
}

pub fn vision_sleep_records_request() -> Vec<u8> {
    get(SLEEP_DATA, &VISION_ALL_RECORDS)
}

pub fn heart_rate_count_request() -> Vec<u8> {
    get(HEART_RATE_COUNT, &ALL_RECORDS)
}

pub fn heart_rate_records_request() -> Vec<u8> {
    get(HEART_RATE_DATA, &ALL_RECORDS)
}

pub fn vision_heart_rate_records_request() -> Vec<u8> {
    get(HEART_RATE_DATA, &VISION_ALL_RECORDS)
}

/// ColorFit Vision only, when its heart-rate count reply reports stress records.
pub fn stress_records_request() -> Vec<u8> {
    get(STRESS_DATA, &VISION_ALL_RECORDS)
}

pub fn delete_heart_rate_records_request() -> Vec<u8> {
    set(DELETE_HEART_RATE, HEART_RATE_RECORDS)
}

pub fn delete_stress_records_request() -> Vec<u8> {
    set(DELETE_HEART_RATE, STRESS_RECORDS)
}

pub(super) fn get(command: u8, payload: &[u8]) -> Vec<u8> {
    encode_frame(command, Request::Get, payload).expect("a short payload always fits a frame")
}

pub(super) fn set(command: u8, argument: u8) -> Vec<u8> {
    encode_frame(command, Request::Set, &[argument])
        .expect("a one-byte payload always fits a frame")
}

pub fn decode_data_counts(payload: &[u8]) -> Result<DataCounts, Error> {
    require_length(payload, 2 * COUNT_LENGTH)?;
    Ok(DataCounts {
        sport: u16_le(payload, 0),
        sleep: u16_le(payload, 2),
        heart_rate: optional_count(payload, 4),
        mood: optional_count(payload, 6),
        blood_pressure: optional_count(payload, 8),
    })
}

/// Two bytes from most watches; ColorFit Vision adds its stress count.
pub fn decode_heart_rate_counts(payload: &[u8]) -> Result<HeartRateCounts, Error> {
    require_length(payload, COUNT_LENGTH)?;
    Ok(HeartRateCounts {
        heart_rate: u16_le(payload, 0),
        stress: optional_count(payload, 2),
    })
}

fn optional_count(payload: &[u8], offset: usize) -> Option<u16> {
    has_field(payload, offset, COUNT_LENGTH).then(|| u16_le(payload, offset))
}

pub fn decode_sport_record(payload: &[u8]) -> Result<SportRecord, Error> {
    require_length(payload, SPORT_RECORD_LENGTH)?;
    Ok(SportRecord {
        index: u16_le(payload, 0),
        at: record_time(payload),
        steps: u32_le(payload, 6),
        calories: u32_le(payload, 10),
        distance_metres: u32_le(payload, 14),
        sport_minutes: has_field(payload, SPORT_MINUTES_OFFSET, 4)
            .then(|| u32_le(payload, SPORT_MINUTES_OFFSET)),
        average_heart_rate: payload.get(SPORT_HEART_RATE_OFFSET).copied(),
        sport_type: payload.get(SPORT_TYPE_OFFSET).copied(),
    })
}

/// ColorFit Vision sends three more bytes that no app reads.
pub fn decode_sleep_record(payload: &[u8]) -> Result<SleepRecord, Error> {
    require_length(payload, SLEEP_RECORD_LENGTH)?;
    Ok(SleepRecord {
        index: u16_le(payload, 0),
        at: record_time(payload),
        mark: sleep_mark(payload[RECORD_HEADER_LENGTH]),
    })
}

fn sleep_mark(code: u8) -> SleepMark {
    match code {
        0 => SleepMark::Stage(SleepStage::Deep),
        1 => SleepMark::Stage(SleepStage::Light),
        2..=4 => SleepMark::Stage(SleepStage::Awake),
        5 => SleepMark::Stage(SleepStage::Rem),
        16 => SleepMark::Start,
        17 | 18 => SleepMark::End,
        other => SleepMark::Stage(SleepStage::Unknown(other)),
    }
}

pub fn decode_heart_rate_record(payload: &[u8]) -> Result<HeartRateRecord, Error> {
    require_exact_length(payload, HEART_RATE_RECORD_LENGTH)?;
    Ok(HeartRateRecord {
        index: u16_le(payload, 0),
        at: record_time(payload),
        bpm: payload[RECORD_HEADER_LENGTH],
    })
}

pub fn decode_stress_record(payload: &[u8]) -> Result<StressRecord, Error> {
    require_length(payload, STRESS_RECORD_LENGTH)?;
    let stress = u16_le(payload, 8);
    Ok(StressRecord {
        index: u16_le(payload, 0),
        at: record_time(payload),
        fatigue: u16_le(payload, 6),
        stress: (stress != NO_READING).then_some(stress),
        spo2_percent: payload
            .get(STRESS_SPO2_OFFSET)
            .copied()
            .filter(|percent| u16::from(*percent) != NO_READING),
    })
}

pub(super) fn record_time(payload: &[u8]) -> UnixSeconds {
    UnixSeconds(u32_le(payload, 2))
}

impl SportRecord {
    /// The record's time marks its end and its start is not documented, so its readings fall at that instant.
    pub fn samples(&self) -> Vec<Sample> {
        [
            Measurement::StepCount(self.steps),
            Measurement::Distance {
                meters: self.distance_metres,
            },
            Measurement::ActiveEnergy {
                kilocalories: divide_rounding_half_up(self.calories, CALORIES_PER_KILOCALORIE),
            },
        ]
        .into_iter()
        .map(|measurement| instant(self.at, measurement))
        .collect()
    }
}

impl HeartRateRecord {
    pub fn sample(&self) -> Sample {
        instant(self.at, Measurement::HeartRate { bpm: self.bpm })
    }
}

impl StressRecord {
    /// Fatigue has no documented scale; a stress score wider than a byte is off the 1 to 99 scale and dropped.
    pub fn samples(&self) -> Vec<Sample> {
        let stress = self
            .stress
            .and_then(|score| u8::try_from(score).ok())
            .map(|score| Measurement::Stress { score });
        let spo2 = self
            .spo2_percent
            .map(|percent| Measurement::OxygenSaturation { percent });
        [stress, spo2]
            .into_iter()
            .flatten()
            .map(|measurement| instant(self.at, measurement))
            .collect()
    }
}

impl SleepRecord {
    /// A stage lasts until the next record; start and end marks carry no stage.
    pub fn sample_until(&self, next: UnixSeconds) -> Option<Sample> {
        let SleepMark::Stage(stage) = self.mark else {
            return None;
        };
        (next > self.at).then_some(Sample {
            start: self.at,
            end: next,
            measurement: Measurement::Sleep(stage),
        })
    }
}

fn instant(at: UnixSeconds, measurement: Measurement) -> Sample {
    Sample {
        start: at,
        end: at,
        measurement,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_08_00: UnixSeconds = UnixSeconds(1_795_939_200);

    #[test]
    fn builds_the_documented_history_requests() {
        let requests = vec![
            data_counts_request(),
            sport_records_request(),
            sleep_records_request(),
            vision_sleep_records_request(),
            heart_rate_count_request(),
            heart_rate_records_request(),
            vision_heart_rate_records_request(),
            stress_records_request(),
            delete_heart_rate_records_request(),
            delete_stress_records_request(),
        ];

        assert_eq!(
            requests,
            vec![
                vec![0x6F, 0x52, 0x70, 0x01, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x54, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x56, 0x70, 0x01, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x56, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x59, 0x70, 0x01, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x5B, 0x70, 0x01, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x5B, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x5F, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x5A, 0x71, 0x01, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x5A, 0x71, 0x01, 0x00, 0x01, 0x8F],
            ]
        );
    }

    #[test]
    fn decodes_every_count_a_full_reply_carries() {
        let payload = [0x05, 0x00, 0x06, 0x00, 0x07, 0x00, 0x08, 0x00, 0x09, 0x00];

        assert_eq!(
            decode_data_counts(&payload),
            Ok(DataCounts {
                sport: 5,
                sleep: 6,
                heart_rate: Some(7),
                mood: Some(8),
                blood_pressure: Some(9)
            })
        );
    }

    #[test]
    fn leaves_out_counts_a_short_reply_lacks() {
        assert_eq!(
            decode_data_counts(&[0x05, 0x00, 0x06, 0x00, 0x07, 0x00]),
            Ok(DataCounts {
                sport: 5,
                sleep: 6,
                heart_rate: Some(7),
                mood: None,
                blood_pressure: None
            })
        );
    }

    #[test]
    fn rejects_counts_without_sport_and_sleep() {
        assert_eq!(
            decode_data_counts(&[0x05, 0x00, 0x06]),
            Err(Error::PayloadTooShort {
                length: 3,
                minimum: 4
            })
        );
    }

    #[test]
    fn decodes_the_vision_stress_count() {
        assert_eq!(
            decode_heart_rate_counts(&[0x0A, 0x00, 0x03, 0x00]),
            Ok(HeartRateCounts {
                heart_rate: 10,
                stress: Some(3)
            })
        );
    }

    #[test]
    fn decodes_a_heart_rate_count_alone() {
        assert_eq!(
            decode_heart_rate_counts(&[0x0A, 0x00]),
            Ok(HeartRateCounts {
                heart_rate: 10,
                stress: None
            })
        );
    }

    #[test]
    fn rejects_an_empty_heart_rate_count() {
        assert_eq!(
            decode_heart_rate_counts(&[0x0A]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn decodes_a_sport_record_with_its_workout_fields() {
        let payload = [
            0x01, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0xD2, 0x04, 0x00, 0x00, 0xC0, 0xDA, 0x00, 0x00,
            0x7A, 0x03, 0x00, 0x00, 0x0C, 0x00, 0x00, 0x00, 0x5F, 0x03,
        ];

        assert_eq!(
            decode_sport_record(&payload),
            Ok(SportRecord {
                index: 1,
                at: NOVEMBER_29_2026_08_00,
                steps: 1_234,
                calories: 56_000,
                distance_metres: 890,
                sport_minutes: Some(12),
                average_heart_rate: Some(95),
                sport_type: Some(3)
            })
        );
    }

    #[test]
    fn leaves_out_workout_fields_a_short_sport_record_lacks() {
        let payload = [
            0x01, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0xD2, 0x04, 0x00, 0x00, 0xC0, 0xDA, 0x00, 0x00,
            0x7A, 0x03, 0x00, 0x00,
        ];

        assert_eq!(
            decode_sport_record(&payload).map(|record| (
                record.sport_minutes,
                record.average_heart_rate,
                record.sport_type
            )),
            Ok((None, None, None))
        );
    }

    #[test]
    fn rejects_a_sport_record_without_its_distance() {
        assert_eq!(
            decode_sport_record(&[0; 17]),
            Err(Error::PayloadTooShort {
                length: 17,
                minimum: 18
            })
        );
    }

    #[test]
    fn decodes_a_sleep_start_record() {
        assert_eq!(
            decode_sleep_record(&[0x02, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x10]),
            Ok(SleepRecord {
                index: 2,
                at: NOVEMBER_29_2026_08_00,
                mark: SleepMark::Start
            })
        );
    }

    #[test]
    fn maps_every_documented_sleep_code() {
        let marks: Vec<_> = [0, 1, 2, 3, 4, 5, 16, 17, 18, 9]
            .into_iter()
            .map(sleep_mark)
            .collect();

        assert_eq!(
            marks,
            vec![
                SleepMark::Stage(SleepStage::Deep),
                SleepMark::Stage(SleepStage::Light),
                SleepMark::Stage(SleepStage::Awake),
                SleepMark::Stage(SleepStage::Awake),
                SleepMark::Stage(SleepStage::Awake),
                SleepMark::Stage(SleepStage::Rem),
                SleepMark::Start,
                SleepMark::End,
                SleepMark::End,
                SleepMark::Stage(SleepStage::Unknown(9)),
            ]
        );
    }

    #[test]
    fn rejects_a_sleep_record_without_its_stage() {
        assert_eq!(
            decode_sleep_record(&[0x02, 0x00, 0x80, 0xDB, 0x0B, 0x6B]),
            Err(Error::PayloadTooShort {
                length: 6,
                minimum: 7
            })
        );
    }

    #[test]
    fn decodes_a_heart_rate_record() {
        assert_eq!(
            decode_heart_rate_record(&[0x03, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x48]),
            Ok(HeartRateRecord {
                index: 3,
                at: NOVEMBER_29_2026_08_00,
                bpm: 72
            })
        );
    }

    #[test]
    fn rejects_a_heart_rate_record_that_is_not_seven_bytes() {
        assert_eq!(
            decode_heart_rate_record(&[0x03, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x48, 0x00]),
            Err(Error::UnexpectedPayloadLength {
                length: 8,
                expected: 7
            })
        );
    }

    #[test]
    fn decodes_a_vision_stress_record_with_spo2() {
        let payload = [
            0x04, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x2C, 0x01, 0x2D, 0x00, 0x61,
        ];

        assert_eq!(
            decode_stress_record(&payload),
            Ok(StressRecord {
                index: 4,
                at: NOVEMBER_29_2026_08_00,
                fatigue: 300,
                stress: Some(45),
                spo2_percent: Some(97)
            })
        );
    }

    #[test]
    fn reads_zero_stress_and_missing_spo2_as_no_reading() {
        let payload = [0x04, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x2C, 0x01, 0x00, 0x00];

        assert_eq!(
            decode_stress_record(&payload).map(|record| (record.stress, record.spo2_percent)),
            Ok((None, None))
        );
    }

    #[test]
    fn reads_a_zero_spo2_as_no_reading() {
        let payload = [
            0x04, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x2C, 0x01, 0x2D, 0x00, 0x00,
        ];

        assert_eq!(
            decode_stress_record(&payload).map(|record| record.spo2_percent),
            Ok(None)
        );
    }

    #[test]
    fn rejects_a_stress_record_without_its_stress_value() {
        assert_eq!(
            decode_stress_record(&[0; 9]),
            Err(Error::PayloadTooShort {
                length: 9,
                minimum: 10
            })
        );
    }

    fn sport_record(calories: u32) -> SportRecord {
        SportRecord {
            index: 1,
            at: NOVEMBER_29_2026_08_00,
            steps: 1_234,
            calories,
            distance_metres: 890,
            sport_minutes: None,
            average_heart_rate: None,
            sport_type: None,
        }
    }

    fn measurements(record: &SportRecord) -> Vec<Measurement> {
        record
            .samples()
            .into_iter()
            .map(|sample| sample.measurement)
            .collect()
    }

    #[test]
    fn reads_a_sport_record_as_steps_distance_and_energy() {
        assert_eq!(
            measurements(&sport_record(56_000)),
            vec![
                Measurement::StepCount(1_234),
                Measurement::Distance { meters: 890 },
                Measurement::ActiveEnergy { kilocalories: 56 },
            ]
        );
    }

    #[test]
    fn rounds_small_calories_half_up_to_kilocalories() {
        assert_eq!(
            measurements(&sport_record(56_500))[2],
            Measurement::ActiveEnergy { kilocalories: 57 }
        );
    }

    #[test]
    fn places_a_sport_record_s_readings_at_its_time() {
        assert_eq!(
            sport_record(56_000).samples()[0],
            Sample {
                start: NOVEMBER_29_2026_08_00,
                end: NOVEMBER_29_2026_08_00,
                measurement: Measurement::StepCount(1_234)
            }
        );
    }

    #[test]
    fn places_a_heart_rate_record_at_its_time() {
        let record = HeartRateRecord {
            index: 3,
            at: NOVEMBER_29_2026_08_00,
            bpm: 72,
        };

        assert_eq!(
            record.sample(),
            Sample {
                start: NOVEMBER_29_2026_08_00,
                end: NOVEMBER_29_2026_08_00,
                measurement: Measurement::HeartRate { bpm: 72 }
            }
        );
    }

    #[test]
    fn turns_a_stress_record_into_its_score_and_spo2() {
        let record = StressRecord {
            index: 4,
            at: NOVEMBER_29_2026_08_00,
            fatigue: 300,
            stress: Some(45),
            spo2_percent: Some(97),
        };

        assert_eq!(
            record
                .samples()
                .into_iter()
                .map(|sample| sample.measurement)
                .collect::<Vec<_>>(),
            vec![
                Measurement::Stress { score: 45 },
                Measurement::OxygenSaturation { percent: 97 }
            ]
        );
    }

    #[test]
    fn drops_a_stress_score_wider_than_a_byte() {
        let record = StressRecord {
            index: 4,
            at: NOVEMBER_29_2026_08_00,
            fatigue: 300,
            stress: Some(256),
            spo2_percent: None,
        };

        assert_eq!(record.samples(), Vec::new());
    }

    #[test]
    fn lasts_a_sleep_stage_until_the_next_record() {
        let record = SleepRecord {
            index: 2,
            at: NOVEMBER_29_2026_08_00,
            mark: SleepMark::Stage(SleepStage::Deep),
        };

        assert_eq!(
            record.sample_until(UnixSeconds(1_795_941_000)),
            Some(Sample {
                start: NOVEMBER_29_2026_08_00,
                end: UnixSeconds(1_795_941_000),
                measurement: Measurement::Sleep(SleepStage::Deep)
            })
        );
    }

    #[test]
    fn gives_a_sleep_start_mark_no_sample() {
        let record = SleepRecord {
            index: 1,
            at: NOVEMBER_29_2026_08_00,
            mark: SleepMark::Start,
        };

        assert_eq!(record.sample_until(UnixSeconds(1_795_941_000)), None);
    }

    #[test]
    fn gives_a_stage_whose_next_record_is_not_later_no_sample() {
        let record = SleepRecord {
            index: 2,
            at: NOVEMBER_29_2026_08_00,
            mark: SleepMark::Stage(SleepStage::Light),
        };

        assert_eq!(record.sample_until(NOVEMBER_29_2026_08_00), None);
    }
}
