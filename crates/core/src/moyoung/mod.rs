//! Moyoung V2, the white-label platform behind many Fire-Boltt, Noise, Boult and Zebronics watches.

mod bind;
mod categories;
mod clock;
mod device;
mod dynamic;
mod error;
mod fields;
mod frame;
mod heart_rate;
mod history;
mod live;
mod parts;
mod records;
mod settings;
mod sleep;
mod spo2;
mod steps;

pub use bind::{
    BindId, BindState, bind_command, bound_vibration_command, decode_bind_state,
    remove_bond_command,
};
pub use categories::{
    calories_category_request, decode_calories_category, decode_distance_category,
    decode_steps_category, distance_category_request, half_hour_step_samples, half_hour_steps,
    steps_category_request,
};
pub use clock::{WallClockSeconds, WatchSeconds, set_time_command, set_time_zone_command};
pub use device::{
    DeviceInfo, ProtocolVersion, decode_device_info, dfu_status_request, firmware_version_request,
    protocol_version, protocol_version_request,
};
pub use dynamic::{
    DynamicHeartRatePacket, DynamicHeartRateRecord, DynamicPacketKind,
    decode_dynamic_heart_rate_packet, dynamic_heart_rate_request,
};
pub use error::Error;
pub use frame::{Frame, FrameAssembler, decode_frame, encode_frame};
pub use heart_rate::{
    day_heart_rate_samples, day_heart_rates, decode_timed_heart_rate,
    decode_timing_heart_rate_setting, heart_rate_ring_request, ring_heart_rates,
    set_timing_heart_rate_command, timed_heart_rate_request, timing_heart_rate_setting_request,
};
pub use history::{
    History, LegacyHistory, decode_history, decode_legacy_history, history_heart_rate_request,
    history_sleep_request, history_steps_request, legacy_sleep_request, legacy_steps_request,
};
pub use live::{
    DynamicHeartRateReply, HeartRateReading, LiveHeartRate, decode_dynamic_heart_rate,
    decode_heart_rate_measurement, decode_single_heart_rate, dynamic_heart_rate_start,
    dynamic_heart_rate_stop, single_heart_rate_start, single_heart_rate_stop,
};
pub use parts::{DayPart, MinuteRing};
pub use records::{
    BloodPressureRecord, HeartRateRecord, MeasurementRecords, Spo2Record,
    blood_pressure_records_request, decode_measurement_records, heart_rate_records_request,
    spo2_records_request,
};
pub use settings::{
    FunctionMenu, Gender, TimeSystem, UserInfo, decode_function_menu, set_step_goal_command,
    set_time_system_command, set_user_info_command, support_function_request,
};
pub use sleep::{
    SleepRecord, decode_sleep_records, past_sleep_samples, sleep_samples, sleep_today_request,
};
pub use spo2::{Spo2Reading, decode_spo2_result, spo2_measurement_start, spo2_measurement_stop};
pub use steps::{ActivityTotals, decode_today_activity};
