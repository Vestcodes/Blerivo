use std::num::NonZeroU8;
use std::ops::BitOr;

use super::{Error, Packet, encode_packet};
use crate::readings::Measurement;
use crate::session::{LiveMeasurement, UnsupportedMeasurement};

const DATA_COMMAND: u8 = 0x05;
const LIVE_MEASUREMENT_KEY: u8 = 0x23;
const LIVE_RESULT_KEY: u8 = 0x24;
/// Sent with every documented health type; the facts do not name it.
const MEASUREMENT_MODE: u8 = 0x05;
const NO_TYPES: HealthTypes = HealthTypes(0);
const STOP_MINUTES: u8 = 0;
/// Bytes 0-5 are not read by the vendor SDK; heart rate, SpO2, diastolic and systolic follow.
const UNREAD_LENGTH: usize = 6;
const LIVE_READING_LENGTH: usize = UNREAD_LENGTH + 4;

/// What to measure live, combined with `|`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthTypes(u16);

impl HealthTypes {
    pub const HEART_RATE: HealthTypes = HealthTypes(0x0001);
    pub const SPO2: HealthTypes = HealthTypes(0x0002);
    pub const BLOOD_PRESSURE: HealthTypes = HealthTypes(0x0004);
}

impl TryFrom<LiveMeasurement> for HealthTypes {
    type Error = UnsupportedMeasurement;

    fn try_from(measurement: LiveMeasurement) -> Result<Self, UnsupportedMeasurement> {
        match measurement {
            LiveMeasurement::HeartRate => Ok(HealthTypes::HEART_RATE),
            LiveMeasurement::OxygenSaturation => Ok(HealthTypes::SPO2),
            LiveMeasurement::BloodPressure => Ok(HealthTypes::BLOOD_PRESSURE),
            unsupported => Err(UnsupportedMeasurement(unsupported)),
        }
    }
}

impl BitOr for HealthTypes {
    type Output = HealthTypes;

    fn bitor(self, other: HealthTypes) -> HealthTypes {
        HealthTypes(self.0 | other.0)
    }
}

/// Measures `types` for `minutes`; the watch pushes results until the time runs out or the phone stops it.
pub fn live_measurement_request(types: HealthTypes, minutes: NonZeroU8) -> Vec<u8> {
    live_request(types, minutes.get())
}

pub fn stop_live_measurement_request() -> Vec<u8> {
    live_request(NO_TYPES, STOP_MINUTES)
}

fn live_request(types: HealthTypes, minutes: u8) -> Vec<u8> {
    let [types_high, types_low] = types.0.to_be_bytes();
    let value = [types_high, types_low, MEASUREMENT_MODE, minutes];
    encode_packet(DATA_COMMAND, LIVE_MEASUREMENT_KEY, &value)
        .expect("a 4-byte value always fits a packet")
}

/// One pushed result. The facts do not say how the watch marks a value it has not measured yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveReading {
    pub heart_rate_bpm: u8,
    pub spo2_percent: u8,
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
}

impl LiveReading {
    /// The value `measurement` asks for; a zero is taken as not measured yet.
    pub fn value_of(&self, measurement: LiveMeasurement) -> Option<Measurement> {
        match measurement {
            LiveMeasurement::HeartRate if self.heart_rate_bpm != 0 => {
                Some(Measurement::HeartRate {
                    bpm: self.heart_rate_bpm,
                })
            }
            LiveMeasurement::OxygenSaturation if self.spo2_percent != 0 => {
                Some(Measurement::OxygenSaturation {
                    percent: self.spo2_percent,
                })
            }
            LiveMeasurement::BloodPressure
                if self.systolic_mmhg != 0 && self.diastolic_mmhg != 0 =>
            {
                Some(Measurement::BloodPressure {
                    systolic_mmhg: u16::from(self.systolic_mmhg),
                    diastolic_mmhg: u16::from(self.diastolic_mmhg),
                })
            }
            _ => None,
        }
    }
}

/// Reads bytes 6-9; the respiratory, temperature and stress bytes after them are not decoded.
pub fn decode_live_reading(packet: &Packet) -> Result<LiveReading, Error> {
    let value = packet.value_of(DATA_COMMAND, LIVE_RESULT_KEY)?;
    let Some(&[heart_rate, spo2, diastolic, systolic]) =
        value.get(UNREAD_LENGTH..).and_then(<[u8]>::first_chunk)
    else {
        return Err(Error::ValueTooShort {
            length: value.len(),
            minimum: LIVE_READING_LENGTH,
        });
    };
    Ok(LiveReading {
        heart_rate_bpm: heart_rate,
        spo2_percent: spo2,
        systolic_mmhg: systolic,
        diastolic_mmhg: diastolic,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_MINUTE: NonZeroU8 = NonZeroU8::new(1).unwrap();

    fn result(value: &[u8]) -> Packet {
        Packet {
            command: DATA_COMMAND,
            key: LIVE_RESULT_KEY,
            value: value.to_vec(),
        }
    }

    #[test]
    fn starts_the_vendor_apps_one_minute_spo2_measurement() {
        assert_eq!(
            live_measurement_request(HealthTypes::SPO2, ONE_MINUTE),
            vec![0x05, 0x00, 0x23, 0x00, 0x04, 0x00, 0x02, 0x05, 0x01]
        );
    }

    #[test]
    fn combines_health_types_into_one_bitmask() {
        let all = HealthTypes::HEART_RATE | HealthTypes::SPO2 | HealthTypes::BLOOD_PRESSURE;

        assert_eq!(
            live_measurement_request(all, ONE_MINUTE)[5..7],
            [0x00, 0x07]
        );
    }

    #[test]
    fn builds_the_documented_stop_request() {
        assert_eq!(
            stop_live_measurement_request(),
            vec![0x05, 0x00, 0x23, 0x00, 0x04, 0x00, 0x00, 0x05, 0x00]
        );
    }

    #[test]
    fn reads_diastolic_before_systolic() {
        let value = [0, 0, 0, 0, 0, 0, 72, 98, 80, 120, 16];

        assert_eq!(
            decode_live_reading(&result(&value)),
            Ok(LiveReading {
                heart_rate_bpm: 72,
                spo2_percent: 98,
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            })
        );
    }

    #[test]
    fn measures_live_heart_rate_with_health_type_1() {
        assert_eq!(
            HealthTypes::try_from(LiveMeasurement::HeartRate),
            Ok(HealthTypes::HEART_RATE)
        );
    }

    #[test]
    fn has_no_live_measurement_for_stress() {
        assert_eq!(
            HealthTypes::try_from(LiveMeasurement::Stress),
            Err(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }

    #[test]
    fn takes_a_zero_heart_rate_as_not_measured_yet() {
        let reading = LiveReading {
            heart_rate_bpm: 0,
            spo2_percent: 98,
            systolic_mmhg: 120,
            diastolic_mmhg: 80,
        };

        assert_eq!(reading.value_of(LiveMeasurement::HeartRate), None);
    }

    #[test]
    fn gives_blood_pressure_once_both_values_are_measured() {
        let reading = LiveReading {
            heart_rate_bpm: 72,
            spo2_percent: 98,
            systolic_mmhg: 120,
            diastolic_mmhg: 80,
        };

        assert_eq!(
            reading.value_of(LiveMeasurement::BloodPressure),
            Some(Measurement::BloodPressure {
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            })
        );
    }

    #[test]
    fn rejects_a_result_without_blood_pressure() {
        assert_eq!(
            decode_live_reading(&result(&[0, 0, 0, 0, 0, 0, 72, 98, 80])),
            Err(Error::ValueTooShort {
                length: 9,
                minimum: 10
            })
        );
    }
}
