use super::history::{FITNESS_CLASS, day_history_request, u8_slots, u16_slots, validate_day_range};
use super::{Error, encode_frame};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, SkinTemperatureSample, SlotReading, Spo2Sample,
    slot_samples,
};
use crate::time::{LocalDay, MinuteOfDay};

const GET_SKIN_TEMPERATURE_HISTORY: u8 = 0x05;
const GET_SPO2_HISTORY: u8 = 0x26;
const GET_STRESS_HISTORY: u8 = 0xAA;
const READ_MODE: u8 = 0x40;
const STRESS_RECORD_LENGTH: usize = 5;
const STRESS_SLOT_MINUTES: u16 = 15;
const NO_DATA: u16 = 0xFFFF;
const NO_DATA_RECORD_TYPES: [u8; 2] = [0x00, 0xFF];
const BASELINE_RECORD_TYPE: u8 = 0x02;
const READINESS_RECORD_TYPE: u8 = 0x03;
const HUNDREDTHS_PER_POINT: u16 = 100;
const HIGHEST_STRESS_HUNDREDTHS: u16 = 10_000;
const HRV_INDEX_MEAN: f64 = 3.464_679_7;
const HRV_INDEX_STANDARD_DEVIATION: f64 = 2.612_865_9;
const HRV_LOG_SCALE: f64 = 0.81;
const HRV_LOG_MEAN: f64 = 2.95;

/// One 15-minute stress record; stress is in hundredths of a point, HRV in hundredths of the vendor's index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressRecord {
    pub starts_at: MinuteOfDay,
    pub record_type: u8,
    pub hrv_hundredths: Option<u16>,
    pub stress_hundredths: Option<u16>,
}

/// Automatic SpO2, one byte per 5-minute slot.
pub fn spo2_history_request(
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    day_history_request(GET_SPO2_HISTORY, day_offset, start_hour, end_hour)
}

pub fn decode_spo2_history(payload: &[u8], start_hour: u8) -> Vec<Spo2Sample> {
    u8_slots(payload, start_hour)
        .into_iter()
        .map(|(starts_at, percent)| Spo2Sample { starts_at, percent })
        .collect()
}

/// Skin temperature in tenths of a degree Celsius, one u16 per 5-minute slot.
pub fn skin_temperature_history_request(
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    day_history_request(
        GET_SKIN_TEMPERATURE_HISTORY,
        day_offset,
        start_hour,
        end_hour,
    )
}

pub fn decode_skin_temperature_history(
    payload: &[u8],
    start_hour: u8,
) -> Result<Vec<SkinTemperatureSample>, Error> {
    Ok(u16_slots(payload, start_hour)?
        .into_iter()
        .map(|(starts_at, deci_celsius)| SkinTemperatureSample {
            starts_at,
            deci_celsius,
        })
        .collect())
}

/// Stress and HRV in 15-minute slots; the request carries a read-mode byte before the day range.
pub fn stress_history_request(
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    validate_day_range(day_offset, start_hour, end_hour)?;
    encode_frame(
        FITNESS_CLASS,
        GET_STRESS_HISTORY,
        &[READ_MODE, day_offset, start_hour, end_hour],
    )
}

/// Byte 0 echoes the read mode; then 5-byte records: type, HRV (u16 LE), stress (u16 LE), FF FF meaning none.
pub fn decode_stress_history(payload: &[u8], start_hour: u8) -> Result<Vec<StressRecord>, Error> {
    let (_, records) = payload.split_first().ok_or(Error::PayloadTooShort {
        length: 0,
        minimum: 1,
    })?;
    if !records.len().is_multiple_of(STRESS_RECORD_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: records.len(),
            record_length: STRESS_RECORD_LENGTH,
        });
    }
    let first_minute = MinuteOfDay::at(u16::from(start_hour), 0).0;
    let (records, _) = records.as_chunks::<STRESS_RECORD_LENGTH>();
    Ok((first_minute..)
        .step_by(usize::from(STRESS_SLOT_MINUTES))
        .zip(records)
        .map(
            |(minute, [record_type, hrv_low, hrv_high, stress_low, stress_high])| StressRecord {
                starts_at: MinuteOfDay(minute),
                record_type: *record_type,
                hrv_hundredths: optional(u16::from_le_bytes([*hrv_low, *hrv_high])),
                stress_hundredths: optional(u16::from_le_bytes([*stress_low, *stress_high])),
            },
        )
        .collect())
}

impl StressRecord {
    /// Baseline, readiness and no-data records are not measurements.
    fn is_measurement(&self) -> bool {
        !NO_DATA_RECORD_TYPES.contains(&self.record_type)
            && self.record_type != BASELINE_RECORD_TYPE
            && self.record_type != READINESS_RECORD_TYPE
    }

    /// Rounded to a whole point; a stress above 100 gives none.
    fn round_to_score(&self) -> Option<u8> {
        let hundredths = self
            .stress_hundredths
            .filter(|&value| value <= HIGHEST_STRESS_HUNDREDTHS)?;
        let points = (hundredths + HUNDREDTHS_PER_POINT / 2) / HUNDREDTHS_PER_POINT;
        self.is_measurement().then_some(points as u8)
    }
}

impl StressRecord {
    /// The vendor's conversion of the HRV index to whole milliseconds; an index of 0 or a result beyond u16 gives none.
    fn hrv_milliseconds(&self) -> Option<u16> {
        let index = f64::from(self.hrv_hundredths.filter(|&hundredths| hundredths > 0)?)
            / f64::from(HUNDREDTHS_PER_POINT);
        let z_score = (index - HRV_INDEX_MEAN) / HRV_INDEX_STANDARD_DEVIATION;
        let milliseconds = (z_score * HRV_LOG_SCALE + HRV_LOG_MEAN).exp();
        let rounded = (milliseconds + 0.5).floor();
        (self.is_measurement() && rounded <= f64::from(u16::MAX)).then_some(rounded as u16)
    }
}

struct StressScore {
    starts_at: MinuteOfDay,
    score: u8,
}

impl SlotReading for StressScore {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::Stress { score: self.score }
    }
}

/// The stress of each 15-minute slot on `day`.
pub fn stress_samples(
    day: LocalDay,
    records: &[StressRecord],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let scores: Vec<StressScore> = records
        .iter()
        .filter_map(|record| {
            record.round_to_score().map(|score| StressScore {
                starts_at: record.starts_at,
                score,
            })
        })
        .collect();
    slot_samples(day, &scores, STRESS_SLOT_MINUTES)
}

struct HrvReading {
    starts_at: MinuteOfDay,
    milliseconds: u16,
}

impl SlotReading for HrvReading {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::HeartRateVariability {
            milliseconds: self.milliseconds,
        }
    }
}

/// The HRV of each 15-minute slot on `day`, in milliseconds as the vendor converts it; its method is not stated.
pub fn hrv_samples(
    day: LocalDay,
    records: &[StressRecord],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let readings: Vec<HrvReading> = records
        .iter()
        .filter_map(|record| {
            record.hrv_milliseconds().map(|milliseconds| HrvReading {
                starts_at: record.starts_at,
                milliseconds,
            })
        })
        .collect();
    slot_samples(day, &readings, STRESS_SLOT_MINUTES)
}

fn optional(value: u16) -> Option<u16> {
    (value != NO_DATA).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, UnixSeconds, UtcOffset};

    #[test]
    fn requests_a_days_spo2_with_class_01_command_26() {
        assert_eq!(
            spo2_history_request(0, 8, 23),
            Ok(vec![0x01, 0x26, 0x07, 0x00, 0x00, 0x08, 0x17])
        );
    }

    #[test]
    fn places_spo2_slots_five_minutes_apart_and_skips_empty_ones() {
        assert_eq!(
            decode_spo2_history(&[97, 0xFF, 95], 8),
            vec![
                Spo2Sample {
                    starts_at: MinuteOfDay(480),
                    percent: 97
                },
                Spo2Sample {
                    starts_at: MinuteOfDay(490),
                    percent: 95
                },
            ]
        );
    }

    #[test]
    fn requests_a_days_skin_temperature_with_command_05() {
        assert_eq!(
            skin_temperature_history_request(1, 0, 23),
            Ok(vec![0x01, 0x05, 0x07, 0x00, 0x01, 0x00, 0x17])
        );
    }

    #[test]
    fn decodes_skin_temperature_in_tenths_of_a_degree() {
        assert_eq!(
            decode_skin_temperature_history(&[0x56, 0x01, 0xFF, 0xFF], 8),
            Ok(vec![SkinTemperatureSample {
                starts_at: MinuteOfDay(480),
                deci_celsius: 342
            }])
        );
    }

    #[test]
    fn requests_stress_with_the_read_mode_before_the_day_range() {
        assert_eq!(
            stress_history_request(0, 8, 23),
            Ok(vec![0x01, 0xAA, 0x08, 0x00, 0x40, 0x00, 0x08, 0x17])
        );
    }

    #[test]
    fn rejects_a_stress_request_outside_the_kept_week() {
        assert_eq!(
            stress_history_request(7, 0, 23),
            Err(Error::InvalidDayOffset { day_offset: 7 })
        );
    }

    #[test]
    fn decodes_stress_records_fifteen_minutes_apart_after_the_echoed_mode() {
        let payload = [
            0x40, 0x01, 0x34, 0x12, 0xB8, 0x0B, 0x03, 0xFF, 0xFF, 0xFF, 0xFF,
        ];

        assert_eq!(
            decode_stress_history(&payload, 8),
            Ok(vec![
                StressRecord {
                    starts_at: MinuteOfDay(480),
                    record_type: 1,
                    hrv_hundredths: Some(0x1234),
                    stress_hundredths: Some(3_000)
                },
                StressRecord {
                    starts_at: MinuteOfDay(495),
                    record_type: 3,
                    hrv_hundredths: None,
                    stress_hundredths: None
                },
            ])
        );
    }

    #[test]
    fn rejects_stress_records_that_split_a_record() {
        assert_eq!(
            decode_stress_history(&[0x40, 0x01, 0x34], 8),
            Err(Error::InvalidRecordLength {
                length: 2,
                record_length: 5
            })
        );
    }

    #[test]
    fn rejects_an_empty_stress_payload() {
        assert_eq!(
            decode_stress_history(&[], 8),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    const NOVEMBER_29_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        offset: UtcOffset { minutes: 330 },
    };

    fn record(record_type: u8, stress_hundredths: Option<u16>) -> StressRecord {
        StressRecord {
            starts_at: MinuteOfDay(480),
            record_type,
            hrv_hundredths: Some(4_000),
            stress_hundredths,
        }
    }

    fn stress_scores(records: &[StressRecord]) -> Vec<Measurement> {
        stress_samples(NOVEMBER_29_2026_IN_INDIA, records)
            .unwrap()
            .into_iter()
            .map(|sample| sample.measurement)
            .collect()
    }

    #[test]
    fn anchors_a_stress_score_on_a_fifteen_minute_slot() {
        assert_eq!(
            stress_samples(NOVEMBER_29_2026_IN_INDIA, &[record(1, Some(3_000))]),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_920_300),
                measurement: Measurement::Stress { score: 30 },
            }])
        );
    }

    #[test]
    fn rounds_the_hundredths_of_a_point_half_up() {
        assert_eq!(
            stress_scores(&[record(1, Some(4_549)), record(1, Some(4_550))]),
            vec![
                Measurement::Stress { score: 45 },
                Measurement::Stress { score: 46 }
            ]
        );
    }

    #[test]
    fn keeps_a_stress_of_exactly_100() {
        assert_eq!(
            stress_scores(&[record(1, Some(10_000))]),
            vec![Measurement::Stress { score: 100 }]
        );
    }

    #[test]
    fn skips_a_stress_above_100() {
        assert_eq!(stress_scores(&[record(1, Some(10_001))]), vec![]);
    }

    #[test]
    fn skips_a_record_without_a_stress_value() {
        assert_eq!(stress_scores(&[record(1, None)]), vec![]);
    }

    #[test]
    fn skips_baseline_readiness_and_no_data_records() {
        let records = [0x02, 0x03, 0x00, 0xFF].map(|record_type| record(record_type, Some(3_000)));

        assert_eq!(stress_scores(&records), vec![]);
    }

    fn hrv_readings(records: &[StressRecord]) -> Vec<Measurement> {
        hrv_samples(NOVEMBER_29_2026_IN_INDIA, records)
            .unwrap()
            .into_iter()
            .map(|sample| sample.measurement)
            .collect()
    }

    fn hrv_record(record_type: u8, hrv_hundredths: Option<u16>) -> StressRecord {
        StressRecord {
            hrv_hundredths,
            ..record(record_type, None)
        }
    }

    fn hrv(milliseconds: u16) -> Measurement {
        Measurement::HeartRateVariability { milliseconds }
    }

    #[test]
    fn anchors_an_hrv_on_a_fifteen_minute_slot() {
        assert_eq!(
            hrv_samples(NOVEMBER_29_2026_IN_INDIA, &[hrv_record(1, Some(657))]),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_920_300),
                measurement: hrv(50),
            }])
        );
    }

    #[test]
    fn converts_an_hrv_index_to_milliseconds_with_the_vendor_formula() {
        let records = [657, 800, 1_000, 2_972].map(|index| hrv_record(1, Some(index)));

        assert_eq!(
            hrv_readings(&records),
            vec![hrv(50), hrv(78), hrv(145), hrv(65_465)]
        );
    }

    #[test]
    fn rounds_an_hrv_up_from_a_fraction_above_a_half() {
        assert_eq!(hrv_readings(&[hrv_record(1, Some(1))]), vec![hrv(7)]);
    }

    #[test]
    fn skips_an_hrv_beyond_sixteen_bits() {
        assert_eq!(hrv_readings(&[hrv_record(1, Some(2_973))]), vec![]);
    }

    #[test]
    fn skips_an_hrv_index_of_zero() {
        assert_eq!(hrv_readings(&[hrv_record(1, Some(0))]), vec![]);
    }

    #[test]
    fn skips_a_record_without_an_hrv_value() {
        assert_eq!(hrv_readings(&[hrv_record(1, None)]), vec![]);
    }

    #[test]
    fn skips_the_hrv_of_baseline_readiness_and_no_data_records() {
        let records =
            [0x02, 0x03, 0x00, 0xFF].map(|record_type| hrv_record(record_type, Some(657)));

        assert_eq!(hrv_readings(&records), vec![]);
    }
}
