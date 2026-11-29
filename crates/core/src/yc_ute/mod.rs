//! YC / UTE "GloryFit", the headerless protocol behind boAt GloryFit and Crossbeats SmartFit watches.

mod error;
mod features;
mod frame;
mod history;
mod session;
mod sleep;
mod steps;
mod workouts;

pub use error::Error;
pub use features::{
    ACCOUNT_BIND, FeatureBit, FeatureBits, HEART_RATE, REM_SLEEP, SPO2, STRESS, SWIM_HISTORY,
};
pub use frame::{Channel, Command};
pub use session::{
    BindResult, bind_account_command, decode_bind_result, is_time_set, set_time_command,
};
pub use sleep::{SleepFormat, SleepNight, SleepSegment, SleepSync, sleep_history_request};
pub use steps::{HourSteps, StepBout, StepDetail, StepFormat, StepSync, step_history_request};
pub use workouts::{
    HeartRateZones, Pace, SportCounts, SwimRecord, SwimSync, Workout, WorkoutEnd, WorkoutExtras,
    WorkoutSummary, WorkoutSync, swim_history_request, workout_history_request,
};
