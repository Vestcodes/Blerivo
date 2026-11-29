use super::clock::WatchSeconds;
use super::fields::whole_records;
use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::UtcOffset;

const RECORDS_COMMAND: u8 = 0xAB;
const HEART_RATE: u8 = 0x00;
const BLOOD_PRESSURE: u8 = 0x01;
const SPO2: u8 = 0x02;
const RECORDS_HEADER_LENGTH: usize = 2;
const SINGLE_VALUE_RECORD_LENGTH: usize = 5;
const BLOOD_PRESSURE_RECORD_LENGTH: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateRecord {
    pub bpm: u8,
    pub at: WatchSeconds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BloodPressureRecord {
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
    pub at: WatchSeconds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Record {
    pub percent: u8,
    pub at: WatchSeconds,
}

/// A 0xAB reply: the single measurements the watch keeps, each with its time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeasurementRecords {
    HeartRate(Vec<HeartRateRecord>),
    BloodPressure(Vec<BloodPressureRecord>),
    Spo2(Vec<Spo2Record>),
}

impl MeasurementRecords {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        match self {
            MeasurementRecords::HeartRate(records) => {
                records.iter().map(|record| record.sample(offset)).collect()
            }
            MeasurementRecords::BloodPressure(records) => {
                records.iter().map(|record| record.sample(offset)).collect()
            }
            MeasurementRecords::Spo2(records) => {
                records.iter().map(|record| record.sample(offset)).collect()
            }
        }
    }
}

impl HeartRateRecord {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        instant_sample(self.at, offset, Measurement::HeartRate { bpm: self.bpm })
    }
}

impl BloodPressureRecord {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        let measurement = Measurement::BloodPressure {
            systolic_mmhg: u16::from(self.systolic_mmhg),
            diastolic_mmhg: u16::from(self.diastolic_mmhg),
        };
        instant_sample(self.at, offset, measurement)
    }
}

impl Spo2Record {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        let percent = self.percent;
        instant_sample(self.at, offset, Measurement::OxygenSaturation { percent })
    }
}

fn instant_sample(
    at: WatchSeconds,
    offset: UtcOffset,
    measurement: Measurement,
) -> Result<Sample, InstantOutOfRange> {
    let instant = at.instant(offset).ok_or(InstantOutOfRange)?;
    Ok(Sample {
        start: instant,
        end: instant,
        measurement,
    })
}

pub fn heart_rate_records_request() -> Vec<u8> {
    records_request(HEART_RATE)
}

pub fn blood_pressure_records_request() -> Vec<u8> {
    records_request(BLOOD_PRESSURE)
}

pub fn spo2_records_request() -> Vec<u8> {
    records_request(SPO2)
}

fn records_request(kind: u8) -> Vec<u8> {
    encode_frame(RECORDS_COMMAND, &[kind]).expect("a one-byte payload always fits a frame")
}

/// The kind byte, a byte the vendor SDK does not read, then the records.
pub fn decode_measurement_records(payload: &[u8]) -> Result<MeasurementRecords, Error> {
    let [kind, _unread, records @ ..] = payload else {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum: RECORDS_HEADER_LENGTH,
        });
    };
    match *kind {
        HEART_RATE => Ok(MeasurementRecords::HeartRate(single_value_records(
            records,
            |bpm, at| HeartRateRecord { bpm, at },
        )?)),
        BLOOD_PRESSURE => Ok(MeasurementRecords::BloodPressure(blood_pressure_records(
            records,
        )?)),
        SPO2 => Ok(MeasurementRecords::Spo2(single_value_records(
            records,
            |percent, at| Spo2Record { percent, at },
        )?)),
        subcommand => Err(Error::UnexpectedSubcommand { subcommand }),
    }
}

/// Five bytes per record: the value, then the watch time as u32 LE.
pub(super) fn single_value_records<R>(
    bytes: &[u8],
    record: impl Fn(u8, WatchSeconds) -> R,
) -> Result<Vec<R>, Error> {
    Ok(whole_records::<SINGLE_VALUE_RECORD_LENGTH>(bytes)?
        .iter()
        .map(|[value, time @ ..]| record(*value, WatchSeconds(u32::from_le_bytes(*time))))
        .collect())
}

fn blood_pressure_records(bytes: &[u8]) -> Result<Vec<BloodPressureRecord>, Error> {
    Ok(whole_records::<BLOOD_PRESSURE_RECORD_LENGTH>(bytes)?
        .iter()
        .map(
            |[systolic_mmhg, diastolic_mmhg, time @ ..]| BloodPressureRecord {
                systolic_mmhg: *systolic_mmhg,
                diastolic_mmhg: *diastolic_mmhg,
                at: WatchSeconds(u32::from_le_bytes(*time)),
            },
        )
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const EIGHT_AM_IN_INDIA: WatchSeconds = WatchSeconds(1_795_910_400);
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    #[test]
    fn builds_the_documented_heart_rate_records_query() {
        assert_eq!(
            heart_rate_records_request(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0xAB, 0x00]
        );
    }

    #[test]
    fn builds_the_documented_blood_pressure_records_query() {
        assert_eq!(
            blood_pressure_records_request(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0xAB, 0x01]
        );
    }

    #[test]
    fn builds_the_documented_spo2_records_query() {
        assert_eq!(
            spo2_records_request(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0xAB, 0x02]
        );
    }

    #[test]
    fn reads_five_byte_heart_rate_records_after_the_unread_byte() {
        let payload = [
            0x00, 0x09, 72, 0x00, 0x6B, 0x0B, 0x6B, 80, 0x10, 0x79, 0x0B, 0x6B,
        ];

        assert_eq!(
            decode_measurement_records(&payload),
            Ok(MeasurementRecords::HeartRate(vec![
                HeartRateRecord {
                    bpm: 72,
                    at: EIGHT_AM_IN_INDIA
                },
                HeartRateRecord {
                    bpm: 80,
                    at: WatchSeconds(1_795_914_000)
                },
            ]))
        );
    }

    #[test]
    fn reads_six_byte_blood_pressure_records() {
        let payload = [0x01, 0x00, 121, 79, 0x00, 0x6B, 0x0B, 0x6B];

        assert_eq!(
            decode_measurement_records(&payload),
            Ok(MeasurementRecords::BloodPressure(vec![
                BloodPressureRecord {
                    systolic_mmhg: 121,
                    diastolic_mmhg: 79,
                    at: EIGHT_AM_IN_INDIA
                }
            ]))
        );
    }

    #[test]
    fn reads_five_byte_spo2_records() {
        let payload = [0x02, 0x00, 97, 0x00, 0x6B, 0x0B, 0x6B];

        assert_eq!(
            decode_measurement_records(&payload),
            Ok(MeasurementRecords::Spo2(vec![Spo2Record {
                percent: 97,
                at: EIGHT_AM_IN_INDIA
            }]))
        );
    }

    #[test]
    fn rejects_records_of_an_undocumented_kind() {
        assert_eq!(
            decode_measurement_records(&[0x03, 0x00]),
            Err(Error::UnexpectedSubcommand { subcommand: 3 })
        );
    }

    #[test]
    fn rejects_a_reply_shorter_than_its_header() {
        assert_eq!(
            decode_measurement_records(&[0x00]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn rejects_bytes_that_split_a_blood_pressure_record() {
        assert_eq!(
            decode_measurement_records(&[0x01, 0x00, 121, 79, 0x00, 0x6B, 0x0B]),
            Err(Error::InvalidRecordLength {
                length: 5,
                record_length: 6
            })
        );
    }

    #[test]
    fn anchors_a_heart_rate_record_at_its_instant() {
        let record = HeartRateRecord {
            bpm: 72,
            at: EIGHT_AM_IN_INDIA,
        };

        assert_eq!(
            record.sample(INDIA),
            Ok(Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::HeartRate { bpm: 72 },
            })
        );
    }

    #[test]
    fn anchors_an_spo2_record_as_oxygen_saturation() {
        let record = Spo2Record {
            percent: 97,
            at: EIGHT_AM_IN_INDIA,
        };

        assert_eq!(
            record.sample(INDIA).map(|sample| sample.measurement),
            Ok(Measurement::OxygenSaturation { percent: 97 })
        );
    }

    #[test]
    fn turns_every_heart_rate_record_into_a_sample() {
        let records = MeasurementRecords::HeartRate(vec![HeartRateRecord {
            bpm: 72,
            at: EIGHT_AM_IN_INDIA,
        }]);

        assert_eq!(
            records.samples(INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::HeartRate { bpm: 72 },
            }])
        );
    }

    #[test]
    fn turns_every_blood_pressure_record_into_a_sample() {
        let records = MeasurementRecords::BloodPressure(vec![BloodPressureRecord {
            systolic_mmhg: 120,
            diastolic_mmhg: 80,
            at: EIGHT_AM_IN_INDIA,
        }]);

        assert_eq!(records.samples(INDIA).map(|samples| samples.len()), Ok(1));
    }

    #[test]
    fn turns_every_spo2_record_into_a_sample() {
        let records = MeasurementRecords::Spo2(vec![Spo2Record {
            percent: 97,
            at: EIGHT_AM_IN_INDIA,
        }]);

        assert_eq!(records.samples(INDIA).map(|samples| samples.len()), Ok(1));
    }

    #[test]
    fn rejects_a_record_time_before_1970() {
        let record = HeartRateRecord {
            bpm: 72,
            at: WatchSeconds(0),
        };

        assert_eq!(
            record.sample(UtcOffset { minutes: 600 }),
            Err(InstantOutOfRange)
        );
    }
    #[test]
    fn turns_a_blood_pressure_record_into_an_instant_sample() {
        let record = BloodPressureRecord {
            systolic_mmhg: 118,
            diastolic_mmhg: 76,
            at: WatchSeconds(1_795_910_400),
        };

        assert_eq!(
            record.sample(UtcOffset { minutes: 330 }),
            Ok(Sample {
                start: crate::time::UnixSeconds(1_795_919_400),
                end: crate::time::UnixSeconds(1_795_919_400),
                measurement: Measurement::BloodPressure {
                    systolic_mmhg: 118,
                    diastolic_mmhg: 76
                }
            })
        );
    }
}
