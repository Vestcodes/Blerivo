//! EastApex, the protobuf watch protocol behind boAt's Leap Call, Storm Call, Wave Call and others (service 8800).
//!
//! Requests and replies use 8801, watch events 8802 and the history upload 8803; keep one 8801 command in flight.

mod commands;
mod error;
mod events;
mod frame;
mod history;
mod link;
mod live;
mod message;
mod records;
mod session;
mod settings;
mod sleep;
mod sync;
mod workouts;

pub use commands::{
    BatteryStatus, BindingState, ChargeState, HourSystem, WatchInfo, battery_request, bind_request,
    decode_battery, decode_respond, decode_watch_info, features_request, set_time_request,
    watch_info_request,
};
pub use error::Error;
pub use events::{WatchEvent, decode_event};
pub use frame::{Frame, FrameAssembler, PieceSize, decode_frame, encode_frame};
pub use history::{UploadKind, history_ack, upload_request};
pub use records::{
    ActivityRecord, HeartRateRecord, History, RestingHeartRateRecord, SleepNode, SleepRecord,
    Spo2Record, StressLevel, StressRecord, decode_history,
};
pub use session::{EastApexSession, SessionConfig};
pub use settings::{
    Hand, Sex, UserProfile, set_heart_rate_interval_request, set_user_profile_request,
    stress_monitor_off_request, stress_monitor_on_request,
};
pub use sleep::sleep_samples;
pub use workouts::{TrainingEffect, WorkoutAverages, WorkoutHeartRate, WorkoutRecord};
