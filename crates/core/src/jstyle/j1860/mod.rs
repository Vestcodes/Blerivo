//! J-Style 1860 (boAt Wanderer, advertised "GPSfit Pro 1860" or "WANDERER") as blesdk1860 drives it; no bond or PIN.

mod commands;
mod heart_rate;
mod history;
mod live;
mod samples;
mod session;
mod sleep;
mod steps;
mod sync;
mod vitals;
mod workouts;

pub use commands::{
    FirmwareVersion, Sex, UserProfile, decode_battery, decode_device_time, decode_firmware_version,
    get_battery_command, get_device_time_command, get_firmware_version_command, set_time_command,
    set_user_command,
};
pub use heart_rate::{
    MinuteHeartRateRecord, SpotHeartRateRecord, decode_minute_heart_rate, decode_spot_heart_rate,
};
pub use history::{
    History, gps_track_continue_command, gps_track_delete_command, gps_track_start_command,
    history_continue_command, history_delete_command, history_start_command,
};
pub use session::{J1860Session, SessionConfig};
pub use sleep::{SleepRecord, decode_sleep};
pub use steps::{StepsRecord, decode_steps};
pub use vitals::{Spo2Record, VitalsRecord, decode_spo2, decode_vitals};
pub use workouts::{
    GpsPoint, GpsTrackRecord, Sport, WorkoutRecord, decode_gps_track, decode_workouts,
};
