//! TouchGui TG, the NoiseFit "evolve" watch protocol (Noise Evolve 2, ColorFit Pulse 2; service 27F0 or 0AF0).

mod activities;
mod bytes;
mod clock;
mod commands;
mod device;
mod error;
mod frame;
mod health;
mod heart_rate;
mod link;
mod live;
mod packets;
mod session;
mod sleep;
mod steps;
mod sync;
mod vitals;
mod workouts;

pub use activities::{
    Activity, activity_acknowledgement, activity_count_request, activity_request, decode_activity,
    decode_activity_count, ends_activity,
};
pub use clock::WatchTime;
pub use commands::{
    BindOutcome, BindRandom, BindResult, Gender, UserProfile, bind_request, decode_bind_result,
    set_time_request, set_user_profile_request, set_v3_time_request, unbind_request,
};
pub use device::{
    BatteryInfo, DeviceInfo, FeatureCode, FunctionTable, RealtimeData, VersionInfo,
    battery_info_request, decode_battery_info, decode_device_info, decode_realtime_data,
    decode_version_info, device_info_request, extended_function_table_request,
    function_table_request, realtime_data_request, version_info_request,
};
pub use error::Error;
pub use frame::{
    LONG_FRAME_WRITE_LENGTH, ShortFrame, WriteChannel, decode_short_frame, encode_short_frame,
    write_channel,
};
pub use health::{
    HealthDay, HealthDayCounts, SyncCounts, decode_health_day_counts, decode_sync_counts,
    ends_health_day, health_day_acknowledgement, health_day_request, health_sync_end_request,
    health_sync_start_request, sync_counts_request,
};
pub use heart_rate::{
    HeartRateDay, HeartRatePair, HeartRateZone, HeartRateZones, decode_heart_rate_day,
};
pub use session::{SessionConfig, TouchGuiSession};
pub use sleep::{SleepNight, SleepSpan, decode_sleep_night};
pub use steps::{StepSlot, StepsDay, decode_steps_day};
pub use sync::HistoryDays;
pub use vitals::{
    DataRange, Spo2Block, Spo2Reading, StressBlock, StressReading, VitalsType, decode_spo2_block,
    decode_stress_block, vitals_acknowledgement, vitals_request,
};
pub use workouts::{
    GpsBase, SpeedRange, WorkoutDetail, WorkoutDetailEntry, WorkoutPart, WorkoutSummary, ZoneTimes,
    decode_workout_count, decode_workout_detail, decode_workout_size, decode_workout_summary,
    join_workout_data, workout_count_request, workout_data_request, workout_record_done_request,
    workout_record_failed_request, workout_size_request, workout_sync_done_request,
    workout_sync_incomplete_request,
};
