//! Moyoung V2, the white-label platform behind many Fire-Boltt, Noise, Boult and Zebronics watches.

mod bind;
mod blood_pressure;
mod categories;
mod clock;
mod continuous;
mod device;
mod dynamic;
mod ecg;
mod error;
mod fields;
mod frame;
mod heart_rate;
mod history;
mod link;
mod live;
mod parts;
mod records;
mod session;
mod settings;
mod sleep;
mod spo2;
mod steps;
mod stream;
mod sync;
mod temperature;
mod vitals;
mod workouts;

pub use bind::{
    BindId, BindState, bind_command, bound_vibration_command, decode_bind_state, is_bind_state,
    remove_bond_command,
};
pub use blood_pressure::{
    BloodPressureReading, blood_pressure_ring_request, blood_pressure_start, blood_pressure_stop,
    decode_blood_pressure_result, decode_blood_pressure_ring,
};
pub use categories::{
    calories_category_request, decode_calories_category, decode_distance_category,
    decode_steps_category, distance_category_request, half_hour_step_samples, half_hour_steps,
    steps_category_request,
};
pub use clock::{WallClockSeconds, WatchSeconds, set_time_command, set_time_zone_command};
pub use continuous::{
    ContinuousVital, MeasureState, continuous_measuring_off_command,
    continuous_measuring_on_command, continuous_measuring_state_request, decode_measure_state,
};
pub use device::{
    DeviceInfo, ProtocolVersion, decode_device_info, dfu_status_request, firmware_version_request,
    protocol_version, protocol_version_request,
};
pub use dynamic::{
    DynamicHeartRatePacket, DynamicHeartRateRecord, DynamicPacketKind,
    decode_dynamic_heart_rate_packet, dynamic_heart_rate_request,
};
pub use ecg::{
    EcgFrontEnd, EcgStatus, decode_ecg_status, decode_ti_ecg_samples, decode_tyhx_ecg_samples,
    ecg_start_command, ecg_stop_command, is_ecg_status, stored_ecg_recording, stored_ecg_request,
};
pub use error::Error;
pub use frame::{Frame, FrameAssembler, decode_frame, encode_frame, mark_after_mtu_exchange};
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
pub use session::{MoyoungSession, SessionConfig};
pub use settings::{
    FunctionMenu, Gender, TimeSystem, UserInfo, decode_function_menu, set_step_goal_command,
    set_time_system_command, set_user_info_command, support_function_request,
};
pub use sleep::{
    SleepRecord, decode_sleep_records, midnights_crossed, past_sleep_samples, sleep_samples,
    sleep_today_request,
};
pub use spo2::{
    Spo2Reading, day_spo2, day_spo2_samples, decode_spo2_part, decode_spo2_result, ring_spo2,
    set_timing_spo2_command, spo2_measurement_start, spo2_measurement_stop, spo2_ring_request,
    timed_spo2_request, timing_spo2_setting_request,
};
pub use steps::{ActivityTotals, decode_today_activity};
pub use sync::HistoryDays;
pub use temperature::{
    HalfDayTemperatures, TemperatureReply, TimingTemperatureState, decode_temperature_reply,
    decode_temperature_ring, half_day_temperatures, ring_temperatures,
    temperature_measurement_start, temperature_measurement_stop, temperature_ring_request,
    timed_temperature_request, timing_temperature_off_command, timing_temperature_on_command,
    timing_temperature_state_request,
};
pub use vitals::{
    ScheduledVital, Vital, VitalContent, VitalRecord, VitalReply, decode_breath_rate_records,
    decode_hrv_records, decode_hrv_support, decode_stress_records, decode_vital_reply,
    hrv_support_request, scheduled_vital_day_request, scheduled_vital_off_command,
    scheduled_vital_on_command, stress_support_request, vital_measurement_start,
    vital_measurement_stop, vital_records_request,
};
pub use workouts::{
    WorkoutEntry, WorkoutHeartRatePart, WorkoutProgress, WorkoutReply, WorkoutSummary,
    decode_movement_summary, decode_workout_progress, decode_workout_reply,
    movement_summary_request, workout_detail_request, workout_heart_rate_request,
    workout_list_request, workout_progress_request,
};
