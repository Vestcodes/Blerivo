use super::message::{command_frame, encode_uint, number};
use super::records::{HeartRateRecord, Spo2Record, StressLevel, StressRecord, VALID_READING};
use super::{Error, Frame};
use crate::protobuf::{Field, decode_fields};
use crate::readings::Sample;
use crate::session::{LiveMeasurement, UnsupportedMeasurement};
use crate::time::UnixSeconds;

const SEND_REAL_TIME_DATA: u16 = 52;
const REAL_TIME_DATA: u16 = 2007;
const SWITCH_FIELD: u32 = 1;
const SWITCH_ON: u64 = 1;
const HEART_RATE_FIELD: u32 = 5;
const STRESS_FIELD: u32 = 6;
const BLOOD_OXYGEN_FIELD: u32 = 7;

/// The vital a live session takes from the watch's real-time report, which carries all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveChannel {
    HeartRate,
    Stress,
    OxygenSaturation,
}

impl TryFrom<LiveMeasurement> for LiveChannel {
    type Error = UnsupportedMeasurement;

    fn try_from(measurement: LiveMeasurement) -> Result<Self, UnsupportedMeasurement> {
        match measurement {
            LiveMeasurement::HeartRate => Ok(LiveChannel::HeartRate),
            LiveMeasurement::Stress => Ok(LiveChannel::Stress),
            LiveMeasurement::OxygenSaturation => Ok(LiveChannel::OxygenSaturation),
            unsupported => Err(UnsupportedMeasurement(unsupported)),
        }
    }
}

impl LiveChannel {
    /// Switches the real-time report on.
    pub(super) fn start_request() -> Vec<u8> {
        let mut message = Vec::new();
        encode_uint(SWITCH_FIELD, SWITCH_ON, &mut message);
        command_frame(SEND_REAL_TIME_DATA, &message)
    }

    /// The switch off is zero, which proto3 leaves out, so the message is empty.
    pub(super) fn stop_request() -> Vec<u8> {
        command_frame(SEND_REAL_TIME_DATA, &[])
    }

    /// The reading of a real-time report, dated `now`; `None` for any other event, or a report with no reading.
    pub(super) fn sample(self, event: &Frame, now: UnixSeconds) -> Result<Option<Sample>, Error> {
        if event.command != REAL_TIME_DATA {
            return Ok(None);
        }
        let fields = decode_fields(&event.payload)?;
        let sample = match self {
            LiveChannel::HeartRate => reading(&fields, HEART_RATE_FIELD, "hr")?
                .and_then(|bpm| HeartRateRecord { at: now, bpm }.sample()),
            LiveChannel::Stress => reading(&fields, STRESS_FIELD, "pressure")?.and_then(|value| {
                StressRecord {
                    at: now,
                    value,
                    level: StressLevel::Unknown,
                }
                .sample()
            }),
            LiveChannel::OxygenSaturation => reading(&fields, BLOOD_OXYGEN_FIELD, "blood_oxygen")?
                .and_then(|percent| Spo2Record { at: now, percent }.sample()),
        };
        Ok(sample)
    }
}

/// A field the report leaves out or fills with an invalid value gives no reading, as in the history.
fn reading(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<Option<u32>, Error> {
    let value = number(fields, field_number, name)?;
    Ok(VALID_READING.contains(&value).then_some(value))
}
