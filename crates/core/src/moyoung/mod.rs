//! Moyoung V2, the white-label platform behind many Fire-Boltt, Noise, Boult and Zebronics watches.

mod clock;
mod error;
mod frame;
mod heart_rate;
mod sleep;
mod spo2;
mod steps;

pub use clock::{WallClockSeconds, set_time_command};
pub use error::Error;
pub use frame::{Frame, FrameAssembler, decode_frame, encode_frame};
pub use heart_rate::{
    HeartRateSample, TimedHeartRatePart, day_heart_rates, decode_timed_heart_rate,
    timed_heart_rate_request,
};
pub use sleep::{MinuteOfDay, SleepRecord, SleepStage, decode_sleep_records, sleep_today_request};
pub use spo2::{Spo2Reading, decode_spo2_result, spo2_measurement_start, spo2_measurement_stop};
pub use steps::{TodayActivity, decode_today_activity};
