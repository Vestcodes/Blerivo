use std::num::NonZeroU8;
use std::ops::BitOr;

use super::{DeviceInfo, Error, Feature, Packet, encode_packet};
use crate::readings::Measurement;
use crate::session::{LiveMeasurement, UnsupportedMeasurement};

const DATA_COMMAND: u8 = 0x05;
const LIVE_MEASUREMENT_KEY: u8 = 0x23;
const LIVE_RESULT_KEY: u8 = 0x24;
/// Sent with every documented health type; the facts do not name it.
const MEASUREMENT_MODE: u8 = 0x05;
/// A live ECG sends this in place of the mode and the minutes.
const ECG_MODE_AND_FLAG: [u8; 2] = [0x01, 0x01];
const NO_TYPES: HealthTypes = HealthTypes(0);
const STOP_MINUTES: u8 = 0;
/// Bytes 0-5 are not read by the vendor SDK; heart rate, SpO2, diastolic and systolic follow.
const UNREAD_LENGTH: usize = 6;
const LIVE_READING_LENGTH: usize = UNREAD_LENGTH + 4;
const TEMPERATURE_STATUS_OFFSET: usize = 11;
const WRIST_TEMPERATURE_OFFSET: usize = 12;
const STRESS_OFFSET_WITH_TEMPERATURE: usize = 16;
const STRESS_OFFSET_WITHOUT_TEMPERATURE: usize = 11;
/// A temperature status above this is a failed measurement.
const LAST_TEMPERATURE_STATUS_WITHOUT_FAILURE: u8 = 1;
const HUNDREDTHS_PER_DECI_CELSIUS: u16 = 10;

/// What to measure live, combined with `|`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthTypes(u16);

impl HealthTypes {
    pub const HEART_RATE: HealthTypes = HealthTypes(0x0001);
    pub const SPO2: HealthTypes = HealthTypes(0x0002);
    pub const BLOOD_PRESSURE: HealthTypes = HealthTypes(0x0004);
    pub const ECG: HealthTypes = HealthTypes(0x0010);
    pub const SKIN_TEMPERATURE: HealthTypes = HealthTypes(0x0020);
    pub const STRESS: HealthTypes = HealthTypes(0x0040);
}

impl TryFrom<LiveMeasurement> for HealthTypes {
    type Error = UnsupportedMeasurement;

    fn try_from(measurement: LiveMeasurement) -> Result<Self, UnsupportedMeasurement> {
        match measurement {
            LiveMeasurement::HeartRate => Ok(HealthTypes::HEART_RATE),
            LiveMeasurement::OxygenSaturation => Ok(HealthTypes::SPO2),
            LiveMeasurement::BloodPressure => Ok(HealthTypes::BLOOD_PRESSURE),
            LiveMeasurement::SkinTemperature => Ok(HealthTypes::SKIN_TEMPERATURE),
            LiveMeasurement::Stress => Ok(HealthTypes::STRESS),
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
    live_request(types, [MEASUREMENT_MODE, minutes.get()])
}

pub fn stop_live_measurement_request() -> Vec<u8> {
    live_request(NO_TYPES, [MEASUREMENT_MODE, STOP_MINUTES])
}

/// Streams the ECG until the watch ends it or the phone stops it.
pub fn live_ecg_request() -> Vec<u8> {
    live_request(HealthTypes::ECG, ECG_MODE_AND_FLAG)
}

pub fn stop_live_ecg_request() -> Vec<u8> {
    live_request(NO_TYPES, ECG_MODE_AND_FLAG)
}

fn live_request(types: HealthTypes, [mode, last]: [u8; 2]) -> Vec<u8> {
    let [types_high, types_low] = types.0.to_be_bytes();
    let value = [types_high, types_low, mode, last];
    encode_packet(DATA_COMMAND, LIVE_MEASUREMENT_KEY, &value)
        .expect("a 4-byte value always fits a packet")
}

/// Which optional bytes a result carries; the watch's features decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveLayout {
    has_temperature: bool,
    has_stress: bool,
}

impl LiveLayout {
    pub fn of(device: &DeviceInfo) -> Self {
        LiveLayout {
            has_temperature: device.supports(Feature::TEMPERATURE_HISTORY),
            has_stress: device.supports(Feature::STRESS_HISTORY),
        }
    }

    pub fn can_stream(self, measurement: LiveMeasurement) -> bool {
        match measurement {
            LiveMeasurement::SkinTemperature => self.has_temperature,
            LiveMeasurement::Stress => self.has_stress,
            _ => true,
        }
    }

    fn stress_offset(self) -> usize {
        if self.has_temperature {
            STRESS_OFFSET_WITH_TEMPERATURE
        } else {
            STRESS_OFFSET_WITHOUT_TEMPERATURE
        }
    }
}

/// One pushed result. The facts do not say how the watch marks a value it has not measured yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveReading {
    pub heart_rate_bpm: u8,
    pub spo2_percent: u8,
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
    pub temperature_status: Option<u8>,
    pub wrist_temperature_hundredths: Option<i16>,
    pub stress_score: Option<u8>,
}

impl LiveReading {
    /// The value `measurement` asks for; a zero is taken as not measured yet.
    pub fn value_of(&self, measurement: LiveMeasurement) -> Result<Option<Measurement>, Error> {
        match measurement {
            LiveMeasurement::HeartRate if self.heart_rate_bpm != 0 => {
                Ok(Some(Measurement::HeartRate {
                    bpm: self.heart_rate_bpm,
                }))
            }
            LiveMeasurement::OxygenSaturation if self.spo2_percent != 0 => {
                Ok(Some(Measurement::OxygenSaturation {
                    percent: self.spo2_percent,
                }))
            }
            LiveMeasurement::BloodPressure
                if self.systolic_mmhg != 0 && self.diastolic_mmhg != 0 =>
            {
                Ok(Some(Measurement::BloodPressure {
                    systolic_mmhg: u16::from(self.systolic_mmhg),
                    diastolic_mmhg: u16::from(self.diastolic_mmhg),
                }))
            }
            LiveMeasurement::Stress => Ok(self
                .stress_score
                .filter(|&score| score != 0)
                .map(|score| Measurement::Stress { score })),
            LiveMeasurement::SkinTemperature => self.skin_temperature(),
            _ => Ok(None),
        }
    }

    /// A negative or zero temperature is taken as not measured: a wrist is never below freezing.
    fn skin_temperature(&self) -> Result<Option<Measurement>, Error> {
        if let Some(status) = self
            .temperature_status
            .filter(|&status| status > LAST_TEMPERATURE_STATUS_WITHOUT_FAILURE)
        {
            return Err(Error::TemperatureFailed { status });
        }
        Ok(self
            .wrist_temperature_hundredths
            .and_then(|hundredths| u16::try_from(hundredths).ok())
            .filter(|&hundredths| hundredths != 0)
            .map(|hundredths| Measurement::SkinTemperature {
                deci_celsius: (hundredths + HUNDREDTHS_PER_DECI_CELSIUS / 2)
                    / HUNDREDTHS_PER_DECI_CELSIUS,
            }))
    }
}

/// Reads bytes 6-9, then the temperature and stress bytes the watch's `layout` carries; the respiratory byte is
/// not decoded.
pub fn decode_live_reading(packet: &Packet, layout: LiveLayout) -> Result<LiveReading, Error> {
    let value = packet.value_of(DATA_COMMAND, LIVE_RESULT_KEY)?;
    let Some(&[heart_rate, spo2, diastolic, systolic]) =
        value.get(UNREAD_LENGTH..).and_then(<[u8]>::first_chunk)
    else {
        return Err(Error::ValueTooShort {
            length: value.len(),
            minimum: LIVE_READING_LENGTH,
        });
    };
    let temperature_bytes = layout
        .has_temperature
        .then(|| value.get(WRIST_TEMPERATURE_OFFSET..)?.first_chunk())
        .flatten();
    Ok(LiveReading {
        heart_rate_bpm: heart_rate,
        spo2_percent: spo2,
        systolic_mmhg: systolic,
        diastolic_mmhg: diastolic,
        temperature_status: layout
            .has_temperature
            .then(|| value.get(TEMPERATURE_STATUS_OFFSET).copied())
            .flatten(),
        wrist_temperature_hundredths: temperature_bytes.map(|&bytes| i16::from_be_bytes(bytes)),
        stress_score: layout
            .has_stress
            .then(|| value.get(layout.stress_offset()).copied())
            .flatten(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_MINUTE: NonZeroU8 = NonZeroU8::new(1).unwrap();
    const BASIC_LAYOUT: LiveLayout = LiveLayout {
        has_temperature: false,
        has_stress: false,
    };
    const TEMPERATURE_LAYOUT: LiveLayout = LiveLayout {
        has_temperature: true,
        has_stress: true,
    };
    const STRESS_ONLY_LAYOUT: LiveLayout = LiveLayout {
        has_temperature: false,
        has_stress: true,
    };

    fn result(value: &[u8]) -> Packet {
        Packet {
            command: DATA_COMMAND,
            key: LIVE_RESULT_KEY,
            value: value.to_vec(),
        }
    }

    fn reading() -> LiveReading {
        LiveReading {
            heart_rate_bpm: 72,
            spo2_percent: 98,
            systolic_mmhg: 120,
            diastolic_mmhg: 80,
            temperature_status: None,
            wrist_temperature_hundredths: None,
            stress_score: None,
        }
    }

    fn wrist_temperature(status: u8, hundredths: i16) -> LiveReading {
        LiveReading {
            temperature_status: Some(status),
            wrist_temperature_hundredths: Some(hundredths),
            ..reading()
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
    fn builds_the_documented_live_ecg_start() {
        assert_eq!(
            live_ecg_request(),
            vec![0x05, 0x00, 0x23, 0x00, 0x04, 0x00, 0x10, 0x01, 0x01]
        );
    }

    #[test]
    fn builds_the_documented_live_ecg_stop() {
        assert_eq!(
            stop_live_ecg_request(),
            vec![0x05, 0x00, 0x23, 0x00, 0x04, 0x00, 0x00, 0x01, 0x01]
        );
    }

    #[test]
    fn reads_diastolic_before_systolic() {
        let value = [0, 0, 0, 0, 0, 0, 72, 98, 80, 120, 16];

        assert_eq!(
            decode_live_reading(&result(&value), BASIC_LAYOUT),
            Ok(reading())
        );
    }

    #[test]
    fn reads_the_wrist_temperature_as_a_big_endian_i16_at_offset_12() {
        let value = [
            0, 0, 0, 0, 0, 0, 72, 98, 80, 120, 16, 1, 0x0D, 0xB2, 0, 0, 0,
        ];

        assert_eq!(
            decode_live_reading(&result(&value), TEMPERATURE_LAYOUT)
                .map(|reading| reading.wrist_temperature_hundredths),
            Ok(Some(3_506))
        );
    }

    #[test]
    fn reads_the_temperature_status_at_offset_11() {
        let value = [0, 0, 0, 0, 0, 0, 72, 98, 80, 120, 16, 2, 0, 0, 0, 0, 0];

        assert_eq!(
            decode_live_reading(&result(&value), TEMPERATURE_LAYOUT)
                .map(|reading| reading.temperature_status),
            Ok(Some(2))
        );
    }

    #[test]
    fn reads_stress_at_offset_16_when_the_watch_has_temperature() {
        let value = [0, 0, 0, 0, 0, 0, 72, 98, 80, 120, 16, 1, 0, 0, 0, 0, 35];

        assert_eq!(
            decode_live_reading(&result(&value), TEMPERATURE_LAYOUT)
                .map(|reading| reading.stress_score),
            Ok(Some(35))
        );
    }

    #[test]
    fn reads_stress_at_offset_11_when_the_watch_lacks_temperature() {
        let value = [0, 0, 0, 0, 0, 0, 72, 98, 80, 120, 16, 35];

        assert_eq!(
            decode_live_reading(&result(&value), STRESS_ONLY_LAYOUT)
                .map(|reading| reading.stress_score),
            Ok(Some(35))
        );
    }

    #[test]
    fn leaves_stress_unread_when_the_watch_lacks_feature_13() {
        let value = [0, 0, 0, 0, 0, 0, 72, 98, 80, 120, 16, 35];

        assert_eq!(
            decode_live_reading(&result(&value), BASIC_LAYOUT).map(|reading| reading.stress_score),
            Ok(None)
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
    fn measures_live_stress_with_health_type_64() {
        assert_eq!(
            HealthTypes::try_from(LiveMeasurement::Stress),
            Ok(HealthTypes::STRESS)
        );
    }

    #[test]
    fn measures_live_skin_temperature_with_health_type_32() {
        assert_eq!(
            HealthTypes::try_from(LiveMeasurement::SkinTemperature),
            Ok(HealthTypes::SKIN_TEMPERATURE)
        );
    }

    #[test]
    fn has_no_live_measurement_for_heart_rate_variability() {
        assert_eq!(
            HealthTypes::try_from(LiveMeasurement::HeartRateVariability),
            Err(UnsupportedMeasurement(
                LiveMeasurement::HeartRateVariability
            ))
        );
    }

    #[test]
    fn streams_stress_only_when_the_watch_has_feature_13() {
        assert!(!BASIC_LAYOUT.can_stream(LiveMeasurement::Stress));
    }

    #[test]
    fn streams_skin_temperature_only_when_the_watch_has_feature_10() {
        assert!(!STRESS_ONLY_LAYOUT.can_stream(LiveMeasurement::SkinTemperature));
    }

    #[test]
    fn takes_a_zero_heart_rate_as_not_measured_yet() {
        let not_measured = LiveReading {
            heart_rate_bpm: 0,
            ..reading()
        };

        assert_eq!(not_measured.value_of(LiveMeasurement::HeartRate), Ok(None));
    }

    #[test]
    fn gives_blood_pressure_once_both_values_are_measured() {
        assert_eq!(
            reading().value_of(LiveMeasurement::BloodPressure),
            Ok(Some(Measurement::BloodPressure {
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            }))
        );
    }

    #[test]
    fn gives_the_stress_score_as_it_arrives() {
        let stressed = LiveReading {
            stress_score: Some(35),
            ..reading()
        };

        assert_eq!(
            stressed.value_of(LiveMeasurement::Stress),
            Ok(Some(Measurement::Stress { score: 35 }))
        );
    }

    #[test]
    fn takes_a_zero_stress_score_as_not_measured_yet() {
        let not_measured = LiveReading {
            stress_score: Some(0),
            ..reading()
        };

        assert_eq!(not_measured.value_of(LiveMeasurement::Stress), Ok(None));
    }

    #[test]
    fn converts_hundredths_of_a_degree_to_deci_celsius() {
        assert_eq!(
            wrist_temperature(1, 3_420).value_of(LiveMeasurement::SkinTemperature),
            Ok(Some(Measurement::SkinTemperature { deci_celsius: 342 }))
        );
    }

    #[test]
    fn rounds_half_a_deci_degree_up() {
        assert_eq!(
            wrist_temperature(1, 3_425).value_of(LiveMeasurement::SkinTemperature),
            Ok(Some(Measurement::SkinTemperature { deci_celsius: 343 }))
        );
    }

    #[test]
    fn rounds_below_half_a_deci_degree_down() {
        assert_eq!(
            wrist_temperature(1, 3_424).value_of(LiveMeasurement::SkinTemperature),
            Ok(Some(Measurement::SkinTemperature { deci_celsius: 342 }))
        );
    }

    #[test]
    fn takes_a_negative_wrist_temperature_as_not_measured() {
        assert_eq!(
            wrist_temperature(1, -150).value_of(LiveMeasurement::SkinTemperature),
            Ok(None)
        );
    }

    #[test]
    fn takes_a_zero_wrist_temperature_as_not_measured_yet() {
        assert_eq!(
            wrist_temperature(0, 0).value_of(LiveMeasurement::SkinTemperature),
            Ok(None)
        );
    }

    #[test]
    fn fails_the_measurement_when_the_temperature_status_is_above_1() {
        assert_eq!(
            wrist_temperature(2, 3_420).value_of(LiveMeasurement::SkinTemperature),
            Err(Error::TemperatureFailed { status: 2 })
        );
    }

    #[test]
    fn rejects_a_result_without_blood_pressure() {
        assert_eq!(
            decode_live_reading(&result(&[0, 0, 0, 0, 0, 0, 72, 98, 80]), BASIC_LAYOUT),
            Err(Error::ValueTooShort {
                length: 9,
                minimum: 10
            })
        );
    }
}
