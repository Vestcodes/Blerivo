use super::{CommandFrame, Error, Payload, encode_command_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample, joules_from_calories};
use crate::session::{LiveMeasurement, SessionError, UnsupportedMeasurement};
use crate::time::{LocalDay, UnixSeconds, UtcOffset};

const START_MEASUREMENT: u8 = 0x69;
const STOP_MEASUREMENT: u8 = 0x6A;
const FIRST_TYPE_WITH_START_ARGUMENT: u8 = 0x03;
/// Sent after types 03 and up, 00 below; the facts do not say what it means.
const START_ARGUMENT: u8 = 0x25;
const NO_START_ARGUMENT: u8 = 0x00;
const MEASUREMENT_OK: u8 = 0x00;
const DEVICE_NOTIFY: u8 = 0x73;
const LIVE_ACTIVITY_TYPE: u8 = 0x12;
const NO_READING: u8 = 0;
pub(super) const TEMPERATURE_BASE_DECI_CELSIUS: u16 = 200;

/// The on-demand measurements the facts decode; the vendor app offers only heart rate, SpO2 and stress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingMeasurement {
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

impl RingMeasurement {
    const ALL: [RingMeasurement; 5] = [
        RingMeasurement::HeartRate,
        RingMeasurement::Spo2,
        RingMeasurement::Stress,
        RingMeasurement::Hrv,
        RingMeasurement::Temperature,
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
            RingMeasurement::HeartRate => LiveReading::HeartRate { bpm: value },
            RingMeasurement::Spo2 => LiveReading::Spo2 { percent: value },
            RingMeasurement::Stress => LiveReading::Stress { score: value },
            RingMeasurement::Hrv => LiveReading::Hrv { value },
            RingMeasurement::Temperature => LiveReading::Temperature {
                deci_celsius: u16::from(value) + TEMPERATURE_BASE_DECI_CELSIUS,
            },
        }
    }
}

/// The ring repeats readings until stopped; the vendor app stops after 30 seconds.
pub fn start_measurement_command(measurement: RingMeasurement) -> Vec<u8> {
    encode_command_frame(
        START_MEASUREMENT,
        &[measurement as u8, measurement.start_argument()],
    )
    .expect("a two-byte payload always fits a frame")
}

/// Ends a measurement, echoing its type and the last value received.
pub fn stop_measurement_command(measurement: RingMeasurement, last_value: u8) -> Vec<u8> {
    encode_command_frame(STOP_MEASUREMENT, &[measurement as u8, last_value])
        .expect("a two-byte payload always fits a frame")
}

/// Type, status (00 is a successful measurement), then the value byte.
pub fn decode_live_reading(payload: &Payload) -> Result<LiveReading, Error> {
    let [kind, status, value, ..] = *payload;
    if status != MEASUREMENT_OK {
        return Err(Error::MeasurementFailed { kind, status });
    }
    let measurement = RingMeasurement::from_code(kind).ok_or(Error::UnknownMeasurement { kind })?;
    Ok(measurement.reading(value))
}

/// What a live session streams: an on-demand measurement the ring repeats until stopped, or the day's activity
/// totals it pushes unasked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveChannel {
    Measurement(RingMeasurement),
    Activity,
}

impl TryFrom<LiveMeasurement> for LiveChannel {
    type Error = UnsupportedMeasurement;

    fn try_from(measurement: LiveMeasurement) -> Result<Self, UnsupportedMeasurement> {
        match measurement {
            LiveMeasurement::HeartRate => Ok(LiveChannel::Measurement(RingMeasurement::HeartRate)),
            LiveMeasurement::OxygenSaturation => {
                Ok(LiveChannel::Measurement(RingMeasurement::Spo2))
            }
            LiveMeasurement::Stress => Ok(LiveChannel::Measurement(RingMeasurement::Stress)),
            LiveMeasurement::Activity => Ok(LiveChannel::Activity),
            unsupported => Err(UnsupportedMeasurement(unsupported)),
        }
    }
}

/// The instant a reading arrives and the offset that places it in the local day.
#[derive(Debug, Clone, Copy)]
pub(super) struct LiveMoment {
    pub(super) now: UnixSeconds,
    pub(super) offset: UtcOffset,
}

/// What one frame gave a live session: its samples and the raw value the stop frame must echo.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct LiveFrame {
    pub(super) samples: Vec<Sample>,
    pub(super) value: Option<u8>,
}

impl LiveChannel {
    /// The activity totals arrive without a request.
    pub(super) fn start_request(self) -> Option<Vec<u8>> {
        match self {
            LiveChannel::Measurement(measurement) => Some(start_measurement_command(measurement)),
            LiveChannel::Activity => None,
        }
    }

    pub(super) fn stop_request(self, last_value: u8) -> Option<Vec<u8>> {
        match self {
            LiveChannel::Measurement(measurement) => {
                Some(stop_measurement_command(measurement, last_value))
            }
            LiveChannel::Activity => None,
        }
    }

    /// Frames that are not this channel's readings give nothing.
    pub(super) fn take(
        self,
        frame: &CommandFrame,
        moment: LiveMoment,
    ) -> Result<LiveFrame, SessionError> {
        match self {
            LiveChannel::Measurement(measurement) => {
                Ok(measurement_frame(measurement, frame, moment)?)
            }
            LiveChannel::Activity => Ok(LiveFrame {
                samples: day_totals(frame, moment)?,
                value: None,
            }),
        }
    }
}

fn measurement_frame(
    measurement: RingMeasurement,
    frame: &CommandFrame,
    moment: LiveMoment,
) -> Result<LiveFrame, Error> {
    let [kind, _, value, ..] = frame.payload;
    if frame.command != START_MEASUREMENT || kind != measurement as u8 {
        return Ok(LiveFrame::default());
    }
    let sample = decode_live_reading(&frame.payload)?
        .sample()
        .map(|measurement| Sample {
            start: moment.now,
            end: moment.now,
            measurement,
        });
    Ok(LiveFrame {
        samples: sample.into_iter().collect(),
        value: Some(value),
    })
}

impl LiveReading {
    /// The facts state no range for a live reply, so only a zero is skipped; the other types are not streamed.
    fn sample(self) -> Option<Measurement> {
        match self {
            LiveReading::HeartRate { bpm } if bpm != NO_READING => {
                Some(Measurement::HeartRate { bpm })
            }
            LiveReading::Spo2 { percent } if percent != NO_READING => {
                Some(Measurement::OxygenSaturation { percent })
            }
            LiveReading::Stress { score } if score != NO_READING => {
                Some(Measurement::Stress { score })
            }
            _ => None,
        }
    }
}

/// Data type 12 of a device notification: steps, calories in thousandths of a kilocalorie and distance in metres,
/// each a 3-byte big-endian count for the day so far. The totals run from local midnight to now.
fn day_totals(frame: &CommandFrame, moment: LiveMoment) -> Result<Vec<Sample>, SessionError> {
    let [LIVE_ACTIVITY_TYPE, s0, s1, s2, c0, c1, c2, d0, d1, d2, ..] = frame.payload else {
        return Ok(Vec::new());
    };
    if frame.command != DEVICE_NOTIFY {
        return Ok(Vec::new());
    }
    let midnight = LocalDay::containing(moment.now, moment.offset)
        .instant(0)
        .ok_or(InstantOutOfRange)?;
    let calories = u24_from_big_endian([c0, c1, c2]);
    let meters = u24_from_big_endian([d0, d1, d2]);
    let totals = std::iter::once(Measurement::StepCount(u24_from_big_endian([s0, s1, s2])))
        .chain((meters > 0).then_some(Measurement::Distance { meters }))
        .chain((calories > 0).then(|| Measurement::ActiveEnergy {
            joules: joules_from_calories(calories),
        }));
    Ok(totals
        .map(|measurement| Sample {
            start: midnight,
            end: moment.now,
            measurement,
        })
        .collect())
}

fn u24_from_big_endian([high, middle, low]: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, high, middle, low])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::frame::padded_payload;

    #[test]
    fn starts_heart_rate_without_the_extra_argument() {
        assert_eq!(
            start_measurement_command(RingMeasurement::HeartRate),
            vec![0x69, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x6A]
        );
    }

    #[test]
    fn starts_spo2_with_the_25_argument() {
        assert_eq!(
            start_measurement_command(RingMeasurement::Spo2),
            vec![0x69, 0x03, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x91]
        );
    }

    #[test]
    fn stops_with_the_type_and_last_value() {
        assert_eq!(
            stop_measurement_command(RingMeasurement::HeartRate, 72),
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
