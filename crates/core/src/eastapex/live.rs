use super::message::{command_frame, encode_uint, number};
use super::{Error, Frame};
use crate::protobuf::decode_fields;
use crate::readings::{Measurement, Sample};
use crate::session::{LiveMeasurement, UnsupportedMeasurement};
use crate::time::UnixSeconds;

const SEND_REAL_TIME_DATA: u16 = 52;
const REAL_TIME_DATA: u16 = 2007;
const SWITCH_FIELD: u32 = 1;
const SWITCH_ON: u64 = 1;
const HEART_RATE_FIELD: u32 = 5;
const STRESS_FIELD: u32 = 6;
const BLOOD_OXYGEN_FIELD: u32 = 7;
const NO_READING: u8 = 0;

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
        let (field_number, name) = match self {
            LiveChannel::HeartRate => (HEART_RATE_FIELD, "hr"),
            LiveChannel::Stress => (STRESS_FIELD, "pressure"),
            LiveChannel::OxygenSaturation => (BLOOD_OXYGEN_FIELD, "blood_oxygen"),
        };
        let value = number::<u32>(&fields, field_number, name)?;
        Ok(self.measurement(value).map(|measurement| Sample {
            start: now,
            end: now,
            measurement,
        }))
    }

    /// The facts state no range for a live report, so only a zero, which proto3 sends for an absent field, is
    /// skipped; a value above 255 is skipped too, as a sample cannot hold it.
    fn measurement(self, value: u32) -> Option<Measurement> {
        let value = u8::try_from(value)
            .ok()
            .filter(|value| *value != NO_READING)?;
        Some(match self {
            LiveChannel::HeartRate => Measurement::HeartRate { bpm: value },
            LiveChannel::Stress => Measurement::Stress { score: value },
            LiveChannel::OxygenSaturation => Measurement::OxygenSaturation { percent: value },
        })
    }
}
