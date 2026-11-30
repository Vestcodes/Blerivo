//! IDO V3, the VeryFit protocol behind Noise ColorFit Pro watches, NoiseFit Assist and boAt ProGear (service 0AF0).

mod activity;
mod bytes;
mod commands;
mod day_series;
mod error;
mod health;
mod item_clock;
mod link;
mod live;
mod session;
mod short_frame;
mod sleep;
mod state;
mod sync;
mod vitals;

pub use crate::long_frame::{
    LongFrame, LongFrameAssembler, LongFrameError, decode_long_frame, is_long_frame_chunk,
};
pub use activity::{
    ActivityInterval, DailyActivity, Workout, WorkoutInterval, ZoneMinutes, decode_daily_activity,
    decode_workout,
};
pub use commands::{
    BasicInfo, BatteryInfo, BatteryStatus, BindReply, ChallengeCode, TimeZoneFormat,
    basic_info_request, battery_info_request, bind_request, decode_basic_info, decode_battery_info,
    decode_bind_reply, decode_encrypted_auth_reply, decode_encrypted_code, decode_time_zone_format,
    encrypted_auth_request, encrypted_code_request, extended_function_table_request,
    function_table_request, has_extended_function_table, is_bind_refusal, set_time_request,
};
pub use day_series::{
    DaySeries, HeartRateDay, HeartRateZone, SeriesItem, decode_heart_rate_day, decode_hrv_day,
    decode_spo2_day, decode_stress_day, hrv_samples, spo2_samples, stress_samples,
};
pub use error::Error;
pub use health::{
    HealthDataType, HealthQuery, HealthRecord, HealthReply, HistoryDay, LONG_FRAME_WRITE_LENGTH,
    decode_health_reply, decode_health_size, health_size_request, health_sync_start_request,
    health_sync_stop_request, transfer_abort_status,
};
pub use session::{IdoSession, SessionConfig};
pub use short_frame::{
    ShortFrame, WriteCharacteristic, decode_short_frame, encode_short_frame, write_characteristic,
};
pub use sleep::{SleepNight, SleepSpan, decode_sleep};
pub use state::{Pairing, ResumeOffsets, SyncState};
pub use sync::EarlierDays;
pub use vitals::{
    BloodPressureDay, BloodPressureItem, RespirationDay, RespirationReading, TemperatureItem,
    TemperatureOffsetUnit, TemperatureRecord, decode_blood_pressure_day, decode_respiration_day,
    decode_temperature,
};
