use super::device::{decode_realtime_data, realtime_data_request};
use super::{Error, ShortFrame};
use crate::readings::{Measurement, Sample};
use crate::session::{Clock, LiveMeasurement, LiveSettings, UnsupportedMeasurement};
use crate::time::{LocalDay, UnixSeconds, UtcOffset};

/// A live measurement: what was asked for, the clock that dates its readings and the offset of the local day.
#[derive(Clone, Copy)]
pub(super) struct LiveStream {
    measurement: LiveMeasurement,
    clock: Clock,
    offset: UtcOffset,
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

    /// The samples the watch's answer to the one poll holds; none when it answers something else.
    pub(super) fn take(&self, frame: &ShortFrame) -> Result<Option<Vec<Sample>>, Error> {
        if !frame.answers(&realtime_data_request()) {
            return Ok(None);
        }
        let data = decode_realtime_data(&frame.payload)?;
        let now = (self.clock)();
        Ok(Some(match self.measurement {
            LiveMeasurement::HeartRate => (data.heart_rate_bpm != 0)
                .then_some(Sample {
                    start: now,
                    end: now,
                    measurement: Measurement::HeartRate {
                        bpm: data.heart_rate_bpm,
                    },
                })
                .into_iter()
                .collect(),
            _ => self.steps_today(data.total_steps, now)?,
        }))
    }

    /// The totals count over today: from local midnight to now.
    fn steps_today(&self, steps: u32, now: UnixSeconds) -> Result<Vec<Sample>, Error> {
        let midnight = LocalDay::containing(now, self.offset)
            .instant(0)
            .ok_or(Error::TimeOutOfRange)?;
        Ok(vec![Sample {
            start: midnight,
            end: now,
            measurement: Measurement::StepCount(steps),
        }])
    }
}
