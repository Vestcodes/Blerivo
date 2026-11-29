use super::Error;
use super::clock::unpack_time;
use super::report::{value_head, value_range};
use crate::readings::{InstantOutOfRange, Measurement, Sample, instant_sample};
use crate::time::{LocalDateTime, UtcOffset};

const RECORDS_OFFSET: usize = 3;
const BLOOD_PRESSURE_RECORD_LENGTH: usize = 7;
const SINGLE_VALUE_RECORD_LENGTH: usize = 5;
const TEMPERATURE_RAW_OFFSET: u16 = 300;
const LOWEST_SCORE: u8 = 1;
const HIGHEST_SCORE: u8 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BloodPressureReading {
    pub at: LocalDateTime,
    pub bpm: u8,
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Reading {
    pub at: LocalDateTime,
    pub percent: u8,
}

/// Wrist temperature in tenths of a degree Celsius: the raw byte plus 300.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemperatureReading {
    pub at: LocalDateTime,
    pub tenths_celsius: u16,
}

impl BloodPressureReading {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        let measurement = Measurement::BloodPressure {
            systolic_mmhg: u16::from(self.systolic_mmhg),
            diastolic_mmhg: u16::from(self.diastolic_mmhg),
        };
        instant_sample(self.at, offset, measurement)
    }
}

impl Spo2Reading {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        let measurement = Measurement::OxygenSaturation {
            percent: self.percent,
        };
        instant_sample(self.at, offset, measurement)
    }
}

impl TemperatureReading {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        let measurement = Measurement::SkinTemperature {
            deci_celsius: self.tenths_celsius,
        };
        instant_sample(self.at, offset, measurement)
    }
}

/// A 0 to 100 stress score, passed on by the watch without scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressReading {
    pub at: LocalDateTime,
    pub score: u8,
}

impl StressReading {
    /// None for a score of 0, read as no value, or above 100.
    pub fn sample(&self, offset: UtcOffset) -> Option<Result<Sample, InstantOutOfRange>> {
        let in_range = LOWEST_SCORE <= self.score && self.score <= HIGHEST_SCORE;
        in_range.then(|| {
            let measurement = Measurement::Stress { score: self.score };
            instant_sample(self.at, offset, measurement)
        })
    }
}

pub(super) fn decode_blood_pressure(value: &[u8]) -> Result<Vec<BloodPressureReading>, Error> {
    let records = counted_records::<BLOOD_PRESSURE_RECORD_LENGTH>(value)?;
    Ok(records
        .iter()
        .map(
            |&[time @ .., bpm, systolic_mmhg, diastolic_mmhg]| BloodPressureReading {
                at: record_time(time),
                bpm,
                systolic_mmhg,
                diastolic_mmhg,
            },
        )
        .collect())
}

pub(super) fn decode_spo2(value: &[u8]) -> Result<Vec<Spo2Reading>, Error> {
    let records = counted_records::<SINGLE_VALUE_RECORD_LENGTH>(value)?;
    Ok(records
        .iter()
        .map(|&[time @ .., percent]| Spo2Reading {
            at: record_time(time),
            percent,
        })
        .collect())
}

/// Byte 1, a temperature difference, is logged but not used by the vendor.
pub(super) fn decode_temperature(value: &[u8]) -> Result<Vec<TemperatureReading>, Error> {
    let records = counted_records::<SINGLE_VALUE_RECORD_LENGTH>(value)?;
    Ok(records
        .iter()
        .map(|&[time @ .., raw]| TemperatureReading {
            at: record_time(time),
            tenths_celsius: u16::from(raw) + TEMPERATURE_RAW_OFFSET,
        })
        .collect())
}

pub(super) fn decode_stress(value: &[u8]) -> Result<Vec<StressReading>, Error> {
    let records = counted_records::<SINGLE_VALUE_RECORD_LENGTH>(value)?;
    Ok(records
        .iter()
        .map(|&[time @ .., score]| StressReading {
            at: record_time(time),
            score,
        })
        .collect())
}

/// Byte 2 counts the records that follow; bytes 0 and 1 carry nothing the vendor uses.
fn counted_records<const LENGTH: usize>(value: &[u8]) -> Result<&[[u8; LENGTH]], Error> {
    let [_, _, count] = value_head(value)?;
    let records = value_range(value, RECORDS_OFFSET, usize::from(count) * LENGTH)?;
    Ok(records.as_chunks::<LENGTH>().0)
}

fn record_time(time: [u8; 4]) -> LocalDateTime {
    unpack_time(u32::from_be_bytes(time))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const NOVEMBER_29_2026_08_00: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 8,
        minute: 0,
        second: 0,
    };
    const NOVEMBER_29_2026_08_15_30: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 8,
        minute: 15,
        second: 30,
    };

    #[test]
    fn decodes_stored_blood_pressure() {
        let value = [0x00, 0x00, 0x01, 0x6A, 0xFA, 0x80, 0x00, 72, 120, 80];

        assert_eq!(
            decode_blood_pressure(&value),
            Ok(vec![BloodPressureReading {
                at: NOVEMBER_29_2026_08_00,
                bpm: 72,
                systolic_mmhg: 120,
                diastolic_mmhg: 80,
            }])
        );
    }

    #[test]
    fn decodes_every_counted_spo2_reading() {
        let value = [
            0x00, 0x00, 0x02, 0x6A, 0xFA, 0x80, 0x00, 97, 0x6A, 0xFA, 0x83, 0xDE, 95,
        ];

        assert_eq!(
            decode_spo2(&value),
            Ok(vec![
                Spo2Reading {
                    at: NOVEMBER_29_2026_08_00,
                    percent: 97
                },
                Spo2Reading {
                    at: NOVEMBER_29_2026_08_15_30,
                    percent: 95
                },
            ])
        );
    }

    #[test]
    fn offsets_the_raw_temperature_by_30_degrees() {
        let value = [0x00, 0x05, 0x01, 0x6A, 0xFA, 0x80, 0x00, 66];

        assert_eq!(
            decode_temperature(&value),
            Ok(vec![TemperatureReading {
                at: NOVEMBER_29_2026_08_00,
                tenths_celsius: 366,
            }])
        );
    }

    #[test]
    fn keeps_the_stress_score() {
        let value = [0x00, 0x00, 0x01, 0x6A, 0xFA, 0x80, 0x00, 40];

        assert_eq!(
            decode_stress(&value),
            Ok(vec![StressReading {
                at: NOVEMBER_29_2026_08_00,
                score: 40,
            }])
        );
    }

    #[test]
    fn reads_no_records_when_the_count_is_zero() {
        assert_eq!(decode_spo2(&[0x00, 0x00, 0x00]), Ok(vec![]));
    }

    #[test]
    fn rejects_fewer_records_than_counted() {
        let value = [0x00, 0x00, 0x02, 0x6A, 0xFA, 0x80, 0x00, 97];

        assert_eq!(
            decode_spo2(&value),
            Err(Error::ValueTooShort {
                length: 8,
                minimum: 13
            })
        );
    }
    fn stress_at_08_00(score: u8) -> Option<Result<Sample, InstantOutOfRange>> {
        StressReading {
            at: NOVEMBER_29_2026_08_00,
            score,
        }
        .sample(UtcOffset { minutes: 330 })
    }

    #[test]
    fn turns_a_stress_score_into_an_instant_sample() {
        assert_eq!(
            stress_at_08_00(40),
            Some(Ok(Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::Stress { score: 40 },
            }))
        );
    }

    #[test]
    fn skips_a_stress_score_of_zero() {
        assert_eq!(stress_at_08_00(0), None);
    }

    #[test]
    fn skips_a_stress_score_above_100() {
        assert_eq!(stress_at_08_00(101), None);
    }

    #[test]
    fn keeps_a_stress_score_of_100() {
        assert!(stress_at_08_00(100).is_some());
    }

    #[test]
    fn turns_stored_readings_into_instant_samples() {
        let india = UtcOffset { minutes: 330 };
        let samples = [
            BloodPressureReading {
                at: NOVEMBER_29_2026_08_00,
                bpm: 70,
                systolic_mmhg: 120,
                diastolic_mmhg: 80,
            }
            .sample(india),
            Spo2Reading {
                at: NOVEMBER_29_2026_08_00,
                percent: 97,
            }
            .sample(india),
            TemperatureReading {
                at: NOVEMBER_29_2026_08_00,
                tenths_celsius: 342,
            }
            .sample(india),
        ]
        .map(|sample| sample.map(|sample| (sample.start, sample.measurement)));

        assert_eq!(
            samples,
            [
                Ok((
                    UnixSeconds(1_795_919_400),
                    Measurement::BloodPressure {
                        systolic_mmhg: 120,
                        diastolic_mmhg: 80
                    }
                )),
                Ok((
                    UnixSeconds(1_795_919_400),
                    Measurement::OxygenSaturation { percent: 97 }
                )),
                Ok((
                    UnixSeconds(1_795_919_400),
                    Measurement::SkinTemperature { deci_celsius: 342 }
                )),
            ]
        );
    }
}
