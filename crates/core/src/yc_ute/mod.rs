//! YC / UTE "GloryFit", the headerless protocol behind boAt GloryFit and Crossbeats SmartFit watches.

mod commands;
mod error;
mod features;
mod frame;
mod heart_rate;
mod history;
mod link;
mod live;
mod minutes;
mod resting_heart_rate;
mod session;
mod sleep;
mod spo2;
mod steps;
mod stress;
mod sync;
mod workouts;

pub use commands::{
    BindResult, bind_account_command, decode_bind_result, is_time_set, set_time_command,
};
pub use error::Error;
pub use features::{
    ACCOUNT_BIND, FeatureBit, FeatureBits, HEART_RATE, REM_SLEEP, SPO2, STRESS, SWIM_HISTORY,
};
pub use frame::{Channel, Command};
pub use heart_rate::{
    HeartRateBlock, HeartRateBlockSync, HeartRateFormat, HeartRateRecord, HeartRateRecordSync,
    heart_rate_block_samples, heart_rate_history_request,
};
pub use history::{BlockEnd, BlockStep};
pub use minutes::{MinuteDay, MinuteReading, MinuteSync, minute_samples};
pub use session::{SessionConfig, YcUteSession};
pub use sleep::{
    SleepFormat, SleepNight, SleepSegment, SleepSync, sleep_history_request, sleep_samples,
};
pub use spo2::{Spo2Block, Spo2BlockSync, Spo2Format, spo2_block_samples, spo2_history_request};
pub use steps::{
    HourSteps, StepBout, StepDetail, StepFormat, StepSync, step_history_request, step_samples,
};
pub use stress::{
    StressBlock, StressReading, StressSync, stress_block_samples, stress_history_request,
};
pub use workouts::{
    HeartRateZones, Pace, SportCounts, SwimRecord, SwimSync, Workout, WorkoutEnd, WorkoutExtras,
    WorkoutSummary, WorkoutSync, swim_history_request, workout_history_request,
};
