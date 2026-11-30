use super::tsdb::valid_stress_score;
use super::{AppMessage, Error, WatchEvent};
use crate::readings::{Measurement, Sample};
use crate::session::{Clock, LiveMeasurement, LiveSettings, UnsupportedMeasurement};

const LIVE_TASK_ID: i32 = 3;
/// The facts name a `speak` flag without saying what it does, so the phone never sets it.
const SPEAK_ALOUD: bool = false;

/// A live measurement: what was asked for and the clock that dates each reading.
#[derive(Clone, Copy)]
pub(super) struct LiveStream {
    measurement: LiveMeasurement,
    clock: Clock,
}

/// What one watch event adds to a live session.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct LiveUpdate {
    pub(super) samples: Vec<Sample>,
    /// The watch reported its result and measures no more.
    pub(super) is_final: bool,
}

impl LiveStream {
    pub(super) fn new(settings: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        match settings.measurement {
            LiveMeasurement::HeartRate
            | LiveMeasurement::OxygenSaturation
            | LiveMeasurement::Stress => Ok(LiveStream {
                measurement: settings.measurement,
                clock: settings.clock,
            }),
            unsupported => Err(UnsupportedMeasurement(unsupported)),
        }
    }

    pub(super) fn start_message(&self) -> AppMessage {
        self.switch(true)
    }

    pub(super) fn stop_message(&self) -> AppMessage {
        self.switch(false)
    }

    fn switch(&self, enabled: bool) -> AppMessage {
        match self.measurement {
            LiveMeasurement::HeartRate => AppMessage::live_heart_rate(enabled, SPEAK_ALOUD),
            LiveMeasurement::OxygenSaturation => {
                AppMessage::spo2_measurement(enabled, LIVE_TASK_ID)
            }
            _ => AppMessage::stress_measurement(enabled, LIVE_TASK_ID),
        }
    }

    /// Events of the other measurements, and the watch's answers to the phone, add nothing.
    pub(super) fn take(&self, event: WatchEvent) -> Result<LiveUpdate, Error> {
        let update = match (self.measurement, event) {
            (LiveMeasurement::HeartRate, WatchEvent::LiveHeartRate { bpm }) => {
                Update::reading(Measurement::HeartRate {
                    bpm: narrow(bpm, "heartRate")?,
                })
            }
            (LiveMeasurement::OxygenSaturation, WatchEvent::LiveSpo2 { percent }) => {
                Update::reading(Measurement::OxygenSaturation {
                    percent: narrow(percent, "bloodOxygen")?,
                })
            }
            (LiveMeasurement::OxygenSaturation, WatchEvent::Spo2Result { percent, .. }) => {
                Update::result(Some(Measurement::OxygenSaturation {
                    percent: narrow(percent, "bloodOxygen")?,
                }))
            }
            (LiveMeasurement::Stress, WatchEvent::StressResult { score, .. }) => {
                Update::result(valid_stress_score(score).map(|score| Measurement::Stress { score }))
            }
            _ => return Ok(LiveUpdate::default()),
        };
        Ok(self.dated(update))
    }

    fn dated(&self, update: Update) -> LiveUpdate {
        let now = (self.clock)();
        LiveUpdate {
            samples: update
                .measurement
                .map(|measurement| Sample {
                    start: now,
                    end: now,
                    measurement,
                })
                .into_iter()
                .collect(),
            is_final: update.is_final,
        }
    }
}

struct Update {
    measurement: Option<Measurement>,
    is_final: bool,
}

impl Update {
    fn reading(measurement: Measurement) -> Self {
        Update {
            measurement: Some(measurement),
            is_final: false,
        }
    }

    fn result(measurement: Option<Measurement>) -> Self {
        Update {
            measurement,
            is_final: true,
        }
    }
}

fn narrow(value: i64, name: &'static str) -> Result<u8, Error> {
    u8::try_from(value).map_err(|_| Error::MemberOutOfRange { name })
}
