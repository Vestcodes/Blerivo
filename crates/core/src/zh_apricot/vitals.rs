use super::Error;
use super::records::{record_time, slot_length};
use crate::protobuf::{Field, decode_fields, find_all_bytes, find_bytes};
use crate::readings::{Measurement, Sample};
use crate::time::{LocalDateTime, UnixSeconds};
use crate::zh_common::{big_endian_series, number};

const SLOT_LENGTH_FIELD: u32 = 2;
const SERIES_FIELD: u32 = 3;
const MEASUREMENT_LIST_FIELD: u32 = 2;
const MEASUREMENT_ENTRY_FIELD: u32 = 1;
const MEASUREMENT_TIME_FIELD: u32 = 1;
const MEASUREMENT_VALUE_FIELD: u32 = 2;
const STRESS_FREQUENCY_VERSION_FIELD: u32 = 7;
const HRV_VALUES_FIELD: u32 = 2;
const RESPIRATORY_RATE_VALUES_FIELD: u32 = 2;
const SECONDS_PER_DAY: u32 = 86_400;
const SECONDS_PER_MINUTE: u32 = 60;
const FREQUENCY_IN_SECONDS: u32 = 1;
const NO_STRESS: u32 = 0;

/// A single measurement the wearer took, with its own timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotMeasurement {
    pub at: UnixSeconds,
    pub value: u32,
}

/// One SpO2 percent per slot of `slot_length` minutes from local midnight of the record date; 0 means no reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContinuousSpo2Day {
    pub recorded_at: LocalDateTime,
    pub slot_length: u32,
    pub percent: Vec<u8>,
}

/// Stress per slot of `slot_seconds` from local midnight of the record date, scored 0 to 100; 0 means no reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StressDay {
    pub recorded_at: LocalDateTime,
    pub slot_seconds: u32,
    pub values: Vec<u16>,
}

/// Temperature in hundredths of a degree Celsius per slot of `slot_length` minutes from local midnight of the
/// record date; 0 means no reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemperatureDay {
    pub recorded_at: LocalDateTime,
    pub slot_length: u32,
    pub hundredths_celsius: Vec<u16>,
}

/// Sleep HRV values; the vendor documents neither the HRV kind nor the interval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepHrv {
    pub values: Vec<u8>,
}

pub(super) fn spot_measurements(fields: &[Field<'_>]) -> Result<Vec<SpotMeasurement>, Error> {
    let Some(list) = find_bytes(fields, MEASUREMENT_LIST_FIELD) else {
        return Ok(Vec::new());
    };
    find_all_bytes(&decode_fields(list)?, MEASUREMENT_ENTRY_FIELD)
        .into_iter()
        .map(|entry| {
            let entry = decode_fields(entry)?;
            Ok(SpotMeasurement {
                at: UnixSeconds(number(&entry, MEASUREMENT_TIME_FIELD, "measure_timestamp")?),
                value: number(&entry, MEASUREMENT_VALUE_FIELD, "measure_data")?,
            })
        })
        .collect()
}

pub(super) fn continuous_spo2(fields: &[Field<'_>]) -> Result<ContinuousSpo2Day, Error> {
    Ok(ContinuousSpo2Day {
        recorded_at: record_time(fields)?,
        slot_length: slot_length(fields, "blood_oxygen_frequency")?,
        percent: find_bytes(fields, SERIES_FIELD)
            .unwrap_or_default()
            .to_vec(),
    })
}

/// Seconds per slot when the record flags its frequency in seconds, else minutes.
pub(super) fn slot_seconds(frequency: u32, version: u32) -> u32 {
    if version == FREQUENCY_IN_SECONDS {
        frequency
    } else {
        frequency.saturating_mul(SECONDS_PER_MINUTE)
    }
}

/// Values are one byte, or u16 BE when twice as long.
pub(super) fn stress_day(fields: &[Field<'_>]) -> Result<StressDay, Error> {
    let frequency: u32 = number(fields, SLOT_LENGTH_FIELD, "pressure_frequency")?;
    let version: u32 = number(fields, STRESS_FREQUENCY_VERSION_FIELD, "frequency_version")?;
    let slot_seconds = slot_seconds(frequency, version);
    let slots = SECONDS_PER_DAY
        .checked_div(slot_seconds)
        .ok_or(Error::ValueOutOfRange {
            field: "pressure_frequency",
            value: 0,
        })? as usize;
    let data = find_bytes(fields, SERIES_FIELD).unwrap_or_default();
    let values = if data.len() == slots {
        data.iter().map(|&value| u16::from(value)).collect()
    } else if data.len() == 2 * slots {
        big_endian_series(fields, SERIES_FIELD, "pressure_data")?
    } else {
        return Err(Error::SeriesLengthMismatch {
            field: "pressure_data",
            length: data.len(),
            slots,
        });
    };
    Ok(StressDay {
        recorded_at: record_time(fields)?,
        slot_seconds,
        values,
    })
}

pub(super) fn temperature_day(fields: &[Field<'_>]) -> Result<TemperatureDay, Error> {
    Ok(TemperatureDay {
        recorded_at: record_time(fields)?,
        slot_length: slot_length(fields, "temperature_frequency")?,
        hundredths_celsius: big_endian_series(fields, SERIES_FIELD, "temperature_data")?,
    })
}

pub(super) fn sleep_hrv(fields: &[Field<'_>]) -> SleepHrv {
    SleepHrv {
        values: find_bytes(fields, HRV_VALUES_FIELD)
            .unwrap_or_default()
            .to_vec(),
    }
}

/// One respiratory rate byte per slot from local midnight of the record date, in breaths per minute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RespiratoryRateDay {
    pub recorded_at: LocalDateTime,
    pub breaths_per_minute: Vec<u8>,
}

pub(super) fn respiratory_rate_day(fields: &[Field<'_>]) -> Result<RespiratoryRateDay, Error> {
    Ok(RespiratoryRateDay {
        recorded_at: record_time(fields)?,
        breaths_per_minute: find_bytes(fields, RESPIRATORY_RATE_VALUES_FIELD)
            .unwrap_or_default()
            .to_vec(),
    })
}

/// Spot heart rates as instant samples.
pub fn heart_rate_spot_samples(spots: &[SpotMeasurement]) -> Result<Vec<Sample>, Error> {
    spots
        .iter()
        .map(|spot| {
            let bpm = narrow(spot, "measure_data")?;
            Ok(instant_sample(spot.at, Measurement::HeartRate { bpm }))
        })
        .collect()
}

/// Spot SpO2 readings as instant samples.
pub fn spo2_spot_samples(spots: &[SpotMeasurement]) -> Result<Vec<Sample>, Error> {
    spots
        .iter()
        .map(|spot| {
            let percent = narrow(spot, "measure_data")?;
            Ok(instant_sample(
                spot.at,
                Measurement::OxygenSaturation { percent },
            ))
        })
        .collect()
}

/// Spot stress scores as instant samples; the vendor skips a score of 0.
pub fn stress_spot_samples(spots: &[SpotMeasurement]) -> Result<Vec<Sample>, Error> {
    spots
        .iter()
        .filter(|spot| spot.value > NO_STRESS)
        .map(|spot| {
            let score = narrow(spot, "measure_data")?;
            Ok(instant_sample(spot.at, Measurement::Stress { score }))
        })
        .collect()
}

fn narrow(spot: &SpotMeasurement, field: &'static str) -> Result<u8, Error> {
    u8::try_from(spot.value).map_err(|_| Error::ValueOutOfRange {
        field,
        value: u64::from(spot.value),
    })
}

fn instant_sample(at: UnixSeconds, measurement: Measurement) -> Sample {
    Sample {
        start: at,
        end: at,
        measurement,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zh_apricot::{FitnessRecord, decode_fitness_record};

    const NOVEMBER_29_2026: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 0,
        minute: 0,
        second: 0,
    };

    fn spot(at: u32, value: u32) -> SpotMeasurement {
        SpotMeasurement {
            at: UnixSeconds(at),
            value,
        }
    }

    #[test]
    fn decodes_spot_heart_rates_with_their_timestamps() {
        let reply = [
            0x08, 0x71, 0x4A, 0x18, 0x3A, 0x16, 0x12, 0x14, 0x0A, 0x08, 0x08, 0xA8, 0x9C, 0xAE,
            0xD8, 0x06, 0x10, 0x48, 0x0A, 0x08, 0x08, 0xB8, 0xB8, 0xAE, 0xD8, 0x06, 0x10, 0x4B,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::OfflineHeartRate(vec![
                spot(1_795_919_400, 72),
                spot(1_795_923_000, 75)
            ]))
        );
    }

    #[test]
    fn decodes_spot_spo2_readings() {
        let reply = [
            0x08, 0x71, 0x4A, 0x0E, 0x4A, 0x0C, 0x12, 0x0A, 0x0A, 0x08, 0x08, 0xA8, 0x9C, 0xAE,
            0xD8, 0x06, 0x10, 0x61,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::OfflineSpo2(vec![spot(1_795_919_400, 97)]))
        );
    }

    #[test]
    fn decodes_a_day_of_continuous_spo2() {
        let reply = [
            0x08, 0x71, 0x4A, 0x13, 0x42, 0x11, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0x05, 0x1A, 0x02, 0x61, 0x62,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::ContinuousSpo2(ContinuousSpo2Day {
                recorded_at: NOVEMBER_29_2026,
                slot_length: 5,
                percent: vec![97, 98],
            }))
        );
    }

    #[test]
    fn reads_one_stress_byte_per_slot_with_the_frequency_in_minutes() {
        let reply = [
            0x08, 0x71, 0x4A, 0x14, 0x52, 0x12, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0xD0, 0x05, 0x1A, 0x02, 0x28, 0x32,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::ContinuousStress(StressDay {
                recorded_at: NOVEMBER_29_2026,
                slot_seconds: 43_200,
                values: vec![40, 50],
            }))
        );
    }

    #[test]
    fn reads_big_endian_stress_when_the_series_is_twice_the_slot_count() {
        let reply = [
            0x08, 0x71, 0x4A, 0x16, 0x52, 0x14, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0xD0, 0x05, 0x1A, 0x04, 0x01, 0x00, 0x00, 0x32,
        ];
        let values = match decode_fitness_record(&reply) {
            Ok(FitnessRecord::ContinuousStress(day)) => day.values,
            other => panic!("unexpected {other:?}"),
        };

        assert_eq!(values, vec![256, 50]);
    }

    #[test]
    fn reads_the_stress_frequency_in_seconds_for_version_1() {
        let reply = [
            0x08, 0x71, 0x4A, 0x17, 0x52, 0x15, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0xC0, 0xD1, 0x02, 0x1A, 0x02, 0x28, 0x32, 0x38, 0x01,
        ];
        let slot_seconds = match decode_fitness_record(&reply) {
            Ok(FitnessRecord::ContinuousStress(day)) => day.slot_seconds,
            other => panic!("unexpected {other:?}"),
        };

        assert_eq!(slot_seconds, 43_200);
    }

    #[test]
    fn rejects_a_stress_series_that_fits_neither_width() {
        let reply = [
            0x08, 0x71, 0x4A, 0x15, 0x52, 0x13, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0xD0, 0x05, 0x1A, 0x03, 0x28, 0x32, 0x3C,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Err(Error::SeriesLengthMismatch {
                field: "pressure_data",
                length: 3,
                slots: 2
            })
        );
    }

    #[test]
    fn rejects_a_stress_record_without_a_frequency() {
        let reply = [
            0x08, 0x71, 0x4A, 0x10, 0x52, 0x0E, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x1A, 0x01, 0x28,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Err(Error::ValueOutOfRange {
                field: "pressure_frequency",
                value: 0
            })
        );
    }

    #[test]
    fn decodes_continuous_temperature_in_hundredths_of_a_degree() {
        let reply = [
            0x08, 0x71, 0x4A, 0x13, 0x62, 0x11, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0x05, 0x1A, 0x02, 0x0D, 0x5C,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::ContinuousTemperature(TemperatureDay {
                recorded_at: NOVEMBER_29_2026,
                slot_length: 5,
                hundredths_celsius: vec![3_420],
            }))
        );
    }

    #[test]
    fn keeps_sleep_hrv_values_raw() {
        let reply = [
            0x08, 0x71, 0x4A, 0x07, 0xFA, 0x01, 0x04, 0x12, 0x02, 0x2D, 0x32,
        ];

        assert_eq!(
            decode_fitness_record(&reply),
            Ok(FitnessRecord::SleepHrv(SleepHrv {
                values: vec![45, 50]
            }))
        );
    }

    #[test]
    fn turns_spot_heart_rates_into_instant_samples() {
        assert_eq!(
            heart_rate_spot_samples(&[spot(1_795_919_400, 72)]),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::HeartRate { bpm: 72 },
            }])
        );
    }

    #[test]
    fn turns_spot_spo2_into_oxygen_saturation_samples() {
        let samples = spo2_spot_samples(&[spot(1_795_919_400, 97)]);

        assert_eq!(
            samples.map(|samples| samples[0].measurement),
            Ok(Measurement::OxygenSaturation { percent: 97 })
        );
    }

    #[test]
    fn turns_spot_stress_into_instant_samples_skipping_a_score_of_0() {
        assert_eq!(
            stress_spot_samples(&[spot(1_795_919_400, 0), spot(1_795_923_000, 55)]),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_923_000),
                end: UnixSeconds(1_795_923_000),
                measurement: Measurement::Stress { score: 55 },
            }])
        );
    }

    #[test]
    fn rejects_a_spot_value_too_large_for_its_reading() {
        assert_eq!(
            heart_rate_spot_samples(&[spot(1_795_919_400, 300)]),
            Err(Error::ValueOutOfRange {
                field: "measure_data",
                value: 300
            })
        );
    }
}
