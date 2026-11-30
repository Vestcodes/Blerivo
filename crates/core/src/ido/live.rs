use super::Error;
use super::bytes::{byte_at, u32_at};
use super::short_frame::encode_short_frame;
use crate::readings::{Measurement, Sample};
use crate::session::{Clock, LiveMeasurement, LiveSettings, UnsupportedMeasurement};
use crate::time::{LocalDay, UnixSeconds, UtcOffset};

const GET_COMMAND: u8 = 0x02;
const LIVE_DATA_KEY: u8 = 0xA0;
const TOTAL_STEPS_OFFSET: usize = 0;
const HEART_RATE_OFFSET: usize = 16;

/// A live measurement: what was asked for, the clock that dates its readings and the offset of the local day.
#[derive(Clone, Copy)]
pub(super) struct LiveStream {
    measurement: LiveMeasurement,
    clock: Clock,
    offset: UtcOffset,
}

/// The totals the watch counts today, and the heart rate it holds now; 0 means none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LiveData {
    steps: u32,
    heart_rate_bpm: u8,
}

pub(super) fn live_data_request() -> Vec<u8> {
    encode_short_frame(GET_COMMAND, LIVE_DATA_KEY, &[]).expect("a bare request fits a frame")
}

fn decode_live_data(payload: &[u8]) -> Result<LiveData, Error> {
    Ok(LiveData {
        steps: u32_at(payload, TOTAL_STEPS_OFFSET)?,
        heart_rate_bpm: byte_at(payload, HEART_RATE_OFFSET)?,
    })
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

    /// The reply to the one poll holds the whole reading; the samples it yields are the live session's last.
    pub(super) fn take(&self, payload: &[u8]) -> Result<Vec<Sample>, Error> {
        let data = decode_live_data(payload)?;
        let now = (self.clock)();
        Ok(match self.measurement {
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
            _ => self.steps_today(data.steps, now)?,
        })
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
