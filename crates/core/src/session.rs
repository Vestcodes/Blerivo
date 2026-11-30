//! A watch conversation without I/O: the app performs the Bluetooth requests a session returns and reports what happened.
//!
//! The app keeps one queue. It runs one request at a time, feeds each completion and every notification to
//! [`Session::handle`], and appends the requests that come back. It ends the session when `finished` is set or
//! when no event arrives within its own timeout. Timers run beside the queue and report back when they fire.
//!
//! A live session runs the same handshake, then streams one [`LiveMeasurement`] instead of reading the history. It
//! keeps `finished` unset until the watch ends the measurement or the app calls [`Session::stop`].

use std::error::Error;
use std::fmt;

use crate::readings::{EcgRecording, Sample};
use crate::time::UnixSeconds;

const SIG_BASE_UUID: u128 = 0x0000_0000_0000_1000_8000_0080_5F9B_34FB;
const SHORT_UUID_SHIFT: u32 = 96;

/// A GATT service or characteristic UUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Uuid(pub u128);

impl Uuid {
    /// A 16-bit UUID on the Bluetooth SIG base.
    pub const fn short(value: u16) -> Self {
        Uuid(SIG_BASE_UUID | ((value as u128) << SHORT_UUID_SHIFT))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Characteristic {
    pub service: Uuid,
    pub uuid: Uuid,
}

/// Names a timer so a session can ignore one that fires after it has moved on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimerId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Subscribe(Characteristic),
    Read(Characteristic),
    Write {
        characteristic: Characteristic,
        value: Vec<u8>,
        with_response: bool,
    },
    /// On iOS, which picks the MTU itself, answer with `maximumWriteValueLength(for: .withoutResponse) + 3`.
    RequestMtu {
        mtu: u16,
    },
    /// Wait before the next request; no event follows.
    Pause {
        milliseconds: u32,
    },
    /// Start a timer and go on with the next request at once; report `TimerFired` when it runs out.
    StartTimer {
        id: TimerId,
        milliseconds: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Services are discovered; the session starts here and skips what the watch lacks.
    Connected {
        characteristics: Vec<Characteristic>,
    },
    Subscribed(Characteristic),
    Read {
        characteristic: Characteristic,
        value: Vec<u8>,
    },
    Notified {
        characteristic: Characteristic,
        value: Vec<u8>,
    },
    Written(Characteristic),
    MtuChanged {
        mtu: u16,
    },
    TimerFired(TimerId),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub requests: Vec<Request>,
    pub samples: Vec<Sample>,
    pub ecg_recordings: Vec<EcgRecording>,
    pub finished: bool,
}

pub type SessionError = Box<dyn Error + Send + Sync>;

/// What a live session asks the watch to measure; a watch runs one measurement at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LiveMeasurement {
    HeartRate,
    OxygenSaturation,
    BloodPressure,
    Stress,
    HeartRateVariability,
    SkinTemperature,
    Ecg,
    /// Steps, distance and energy as the watch counts them through the day.
    Activity,
}

/// Reads the current time, so live readings carry the instant they arrived; the SDKs pass the system clock.
pub type Clock = fn() -> UnixSeconds;

/// What a live session needs on top of a driver's own configuration.
#[derive(Debug, Clone, Copy)]
pub struct LiveSettings {
    pub measurement: LiveMeasurement,
    pub clock: Clock,
}

/// The driver cannot stream this measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsupportedMeasurement(pub LiveMeasurement);

impl fmt::Display for UnsupportedMeasurement {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "this watch does not stream {:?}", self.0)
    }
}

impl Error for UnsupportedMeasurement {}

/// Bytes the app stores per watch and hands to the next session, such as a completed bind.
#[derive(Clone, PartialEq, Eq)]
pub struct SavedState(pub Vec<u8>);

impl fmt::Debug for SavedState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "SavedState({} bytes)", self.0.len())
    }
}

pub trait Session {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError>;

    /// What the app must keep for the next sync; store it whenever it changes, even if the sync later fails.
    fn saved_state(&self) -> Option<SavedState> {
        None
    }

    /// Ends the session: run the requests that come back, which stop a live measurement, and go on handling events
    /// until `finished` is set.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        Ok(Progress {
            finished: true,
            ..Progress::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_a_short_uuid_on_the_sig_base() {
        assert_eq!(
            Uuid::short(0xFEE2),
            Uuid(0x0000_FEE2_0000_1000_8000_0080_5F9B_34FB)
        );
    }
}
