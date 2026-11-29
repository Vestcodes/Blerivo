use super::{Error, Payload, encode_command_frame};

const START_MEASUREMENT: u8 = 0x69;
const STOP_MEASUREMENT: u8 = 0x6A;
const FIRST_TYPE_WITH_START_ARGUMENT: u8 = 0x03;
/// Sent after types 03 and up, 00 below; the facts do not say what it means.
const START_ARGUMENT: u8 = 0x25;
const NO_START_ARGUMENT: u8 = 0x00;
const MEASUREMENT_OK: u8 = 0x00;
pub(super) const TEMPERATURE_BASE_DECI_CELSIUS: u16 = 200;

/// The on-demand measurements the facts decode; the vendor app offers only heart rate, SpO2 and stress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveMeasurement {
    HeartRate = 0x01,
    Spo2 = 0x03,
    Stress = 0x08,
    Hrv = 0x0A,
    Temperature = 0x0B,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveReading {
    /// The vendor app reports only non-zero heart rates.
    HeartRate {
        bpm: u8,
    },
    Spo2 {
        percent: u8,
    },
    /// The ring's own score; the vendor SDK swaps scores above 50 for random ones, Blerivo keeps them.
    Stress {
        score: u8,
    },
    /// Unit not stated; likely milliseconds.
    Hrv {
        value: u8,
    },
    /// The ring's temperature, which the vendor calls body temperature.
    Temperature {
        deci_celsius: u16,
    },
}

impl LiveMeasurement {
    const ALL: [LiveMeasurement; 5] = [
        LiveMeasurement::HeartRate,
        LiveMeasurement::Spo2,
        LiveMeasurement::Stress,
        LiveMeasurement::Hrv,
        LiveMeasurement::Temperature,
    ];

    fn from_code(code: u8) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|measurement| *measurement as u8 == code)
    }

    fn start_argument(self) -> u8 {
        if (self as u8) < FIRST_TYPE_WITH_START_ARGUMENT {
            NO_START_ARGUMENT
        } else {
            START_ARGUMENT
        }
    }

    fn reading(self, value: u8) -> LiveReading {
        match self {
            LiveMeasurement::HeartRate => LiveReading::HeartRate { bpm: value },
            LiveMeasurement::Spo2 => LiveReading::Spo2 { percent: value },
            LiveMeasurement::Stress => LiveReading::Stress { score: value },
            LiveMeasurement::Hrv => LiveReading::Hrv { value },
            LiveMeasurement::Temperature => LiveReading::Temperature {
                deci_celsius: u16::from(value) + TEMPERATURE_BASE_DECI_CELSIUS,
            },
        }
    }
}

/// The ring repeats readings until stopped; the vendor app stops after 30 seconds.
pub fn start_measurement_command(measurement: LiveMeasurement) -> Vec<u8> {
    encode_command_frame(
        START_MEASUREMENT,
        &[measurement as u8, measurement.start_argument()],
    )
    .expect("a two-byte payload always fits a frame")
}

/// Ends a measurement, echoing its type and the last value received.
pub fn stop_measurement_command(measurement: LiveMeasurement, last_value: u8) -> Vec<u8> {
    encode_command_frame(STOP_MEASUREMENT, &[measurement as u8, last_value])
        .expect("a two-byte payload always fits a frame")
}

/// Type, status (00 is a successful measurement), then the value byte.
pub fn decode_live_reading(payload: &Payload) -> Result<LiveReading, Error> {
    let [kind, status, value, ..] = *payload;
    if status != MEASUREMENT_OK {
        return Err(Error::MeasurementFailed { kind, status });
    }
    let measurement = LiveMeasurement::from_code(kind).ok_or(Error::UnknownMeasurement { kind })?;
    Ok(measurement.reading(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::frame::padded_payload;

    #[test]
    fn starts_heart_rate_without_the_extra_argument() {
        assert_eq!(
            start_measurement_command(LiveMeasurement::HeartRate),
            vec![0x69, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x6A]
        );
    }

    #[test]
    fn starts_spo2_with_the_25_argument() {
        assert_eq!(
            start_measurement_command(LiveMeasurement::Spo2),
            vec![0x69, 0x03, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x91]
        );
    }

    #[test]
    fn stops_with_the_type_and_last_value() {
        assert_eq!(
            stop_measurement_command(LiveMeasurement::HeartRate, 72),
            vec![0x6A, 0x01, 0x48, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xB3]
        );
    }

    #[test]
    fn maps_each_type_to_its_reading() {
        let readings: Vec<_> = [[0x01, 0, 72], [0x03, 0, 97], [0x0A, 0, 45], [0x0B, 0, 154]]
            .iter()
            .map(|bytes| decode_live_reading(&padded_payload(bytes)))
            .collect();

        assert_eq!(
            readings,
            vec![
                Ok(LiveReading::HeartRate { bpm: 72 }),
                Ok(LiveReading::Spo2 { percent: 97 }),
                Ok(LiveReading::Hrv { value: 45 }),
                Ok(LiveReading::Temperature { deci_celsius: 354 }),
            ]
        );
    }

    #[test]
    fn reports_a_stress_score_above_50_as_the_ring_sent_it() {
        assert_eq!(
            decode_live_reading(&padded_payload(&[0x08, 0, 87])),
            Ok(LiveReading::Stress { score: 87 })
        );
    }

    #[test]
    fn surfaces_a_failed_measurement() {
        assert_eq!(
            decode_live_reading(&padded_payload(&[0x01, 0x02, 0])),
            Err(Error::MeasurementFailed {
                kind: 0x01,
                status: 0x02
            })
        );
    }

    #[test]
    fn rejects_a_type_outside_the_decoded_ones() {
        assert_eq!(
            decode_live_reading(&padded_payload(&[0x02, 0, 120])),
            Err(Error::UnknownMeasurement { kind: 0x02 })
        );
    }
}
