//! Wiiteer, the protocol behind Fire-Boltt watches paired with the Fire-Boltt Fit app.

mod commands;
mod error;
mod fields;
mod frame;
mod history;

pub use commands::{
    Activity, HealthSummary, HourFormat, Sex, UserProfile, battery_request, decode_battery,
    decode_health_summary, decode_live_heart_rate, decode_realtime_activity, device_info_request,
    health_summary_request, realtime_activity_request, set_local_time_command,
    set_phone_os_command, set_user_info_command, set_utc_time_command,
};
pub use error::Error;
pub use frame::{Frame, decode_frame, encode_frame};
pub use history::{
    ActivityHalfDay, HeartRateHalfDay, History, HistoryKind, HourlyActivity, SleepNight,
    SleepSegment, Spo2Day, decode_history, history_request,
};
