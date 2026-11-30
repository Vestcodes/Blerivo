use super::commands::{LIVE_HEART_RATE, heart_rate_switch_request, realtime_activity_request};
use super::link::Link;
use super::{Error, Frame, battery_request, decode_live_heart_rate, decode_realtime_activity};
use crate::readings::{Measurement, Sample, joules_from_calories};
use crate::session::{
    Clock, LiveMeasurement, LiveSettings, Request, TimerId, UnsupportedMeasurement,
};
use crate::time::{LocalDay, UtcOffset};

const KEEP_ALIVE_TIMER: TimerId = TimerId(1);
const KEEP_ALIVE_INTERVAL_MS: u32 = 180_000;

/// A live measurement: what was asked for, the clock that dates its readings and the offset of the local day.
#[derive(Clone, Copy)]
pub(super) struct LiveStream {
    measurement: LiveMeasurement,
    clock: Clock,
    offset: UtcOffset,
}

/// What one watch frame adds to a live session.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct LiveUpdate {
    pub(super) samples: Vec<Sample>,
    /// The watch answered the one request it was asked and measures no more.
    pub(super) is_final: bool,
}

impl LiveStream {
    pub(super) fn new(
        settings: LiveSettings,
        offset: UtcOffset,
    ) -> Result<Self, UnsupportedMeasurement> {
        match settings.measurement {
            LiveMeasurement::HeartRate | LiveMeasurement::Activity => Ok(LiveStream {
                measurement: settings.measurement,
                clock: settings.clock,
                offset,
            }),
            unsupported => Err(UnsupportedMeasurement(unsupported)),
        }
    }

    /// Heart rate streams until switched off, so the vendor's battery read keeps the link checked every 180 s.
    pub(super) fn start(&self, link: Link) -> Vec<Request> {
        match self.measurement {
            LiveMeasurement::HeartRate => {
                let mut requests = link.send(heart_rate_switch_request(true));
                requests.push(keep_alive_timer());
                requests
            }
            _ => link.send(realtime_activity_request()),
        }
    }

    /// The frame that ends the measurement; the totals need none.
    pub(super) fn stop_frame(&self) -> Option<Vec<u8>> {
        matches!(self.measurement, LiveMeasurement::HeartRate)
            .then(|| heart_rate_switch_request(false))
    }

    pub(super) fn keep_alive(&self, link: Link, timer: TimerId) -> Vec<Request> {
        if timer != KEEP_ALIVE_TIMER {
            return Vec::new();
        }
        let mut requests = link.send(battery_request());
        requests.push(keep_alive_timer());
        requests
    }

    /// Frames of the other measurement, and the watch's answers to the phone, add nothing.
    pub(super) fn take(&self, frame: &Frame) -> Result<LiveUpdate, Error> {
        match self.measurement {
            LiveMeasurement::HeartRate if frame.command == LIVE_HEART_RATE => {
                let heart_rate = decode_live_heart_rate(&frame.payload)?;
                Ok(LiveUpdate {
                    samples: heart_rate
                        .map(|bpm| self.instant(Measurement::HeartRate { bpm }))
                        .into_iter()
                        .collect(),
                    is_final: false,
                })
            }
            LiveMeasurement::Activity if frame.answers(&realtime_activity_request()) => {
                self.totals(&frame.payload)
            }
            _ => Ok(LiveUpdate::default()),
        }
    }

    /// The totals count over today: from local midnight to now.
    fn totals(&self, payload: &[u8]) -> Result<LiveUpdate, Error> {
        let totals = decode_realtime_activity(payload)?;
        let now = (self.clock)();
        let midnight = LocalDay::containing(now, self.offset)
            .instant(0)
            .ok_or(Error::TimeOutOfRange)?;
        let since_midnight = |measurement| Sample {
            start: midnight,
            end: now,
            measurement,
        };
        Ok(LiveUpdate {
            samples: vec![
                since_midnight(Measurement::StepCount(totals.steps)),
                since_midnight(Measurement::Distance {
                    meters: totals.distance_metres,
                }),
                since_midnight(Measurement::ActiveEnergy {
                    joules: joules_from_calories(totals.calories),
                }),
            ],
            is_final: true,
        })
    }

    fn instant(&self, measurement: Measurement) -> Sample {
        let now = (self.clock)();
        Sample {
            start: now,
            end: now,
            measurement,
        }
    }
}

fn keep_alive_timer() -> Request {
    Request::StartTimer {
        id: KEEP_ALIVE_TIMER,
        milliseconds: KEEP_ALIVE_INTERVAL_MS,
    }
}
