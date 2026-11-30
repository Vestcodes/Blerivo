//! Topstep FitCloud, the protocol behind some Noise, boAt and Boult watches (service 01FF).

mod cipher;
mod clock;
mod commands;
mod device;
mod error;
mod frame;
mod history;
mod link;
mod live;
mod live_ecg;
mod packet;
mod records;
mod samples;
mod session;
mod sync;

pub use cipher::{MacAddress, SequenceId, SessionKey, UserId};
pub use clock::{RecordTime, set_time_request};
pub use commands::{
    Sex, UserProfile, bind_request, decode_bind_result, decode_login_result, decode_unbind_result,
    login_request, sdk_functions_request, unbind_request, user_profile_request,
};
pub use device::{
    BatteryStatus, DeviceInfo, Feature, battery_request, config_request, decode_battery,
    decode_battery_message, decode_device_info, extra_firmware_request, is_extra_firmware_reply,
};
pub use error::Error;
pub use frame::{
    BatchSize, DataFrame, FrameReceiver, Plain, Protection, Received, ack_frame, decode_frame,
    error_ack_frame, frame_writes,
};
pub use history::{
    HistoryReceiver, SyncType, TodayTotals, decode_heart_rate_list, decode_sync_check,
    decode_sync_size, decode_today_totals, exit_sleep_request, heart_rate_list_request,
    sync_accepted_request, sync_check_request, sync_rejected_request, sync_request,
    sync_size_request, today_totals_request,
};
pub use live::{
    HealthTypes, LiveLayout, LiveReading, decode_live_reading, live_ecg_request,
    live_measurement_request, stop_live_ecg_request, stop_live_measurement_request,
};
pub use packet::{Packet, decode_packets, encode_packet};
pub use records::{
    BloodPressureRecord, EcgRecord, HeartRateRecord, MeasuredBloodPressure,
    MeasuredBloodPressureLayout, MeasuredTemperature, MeasuredValue, RespirationRecord,
    SleepChange, SleepDayStart, SleepSlot, Spo2Record, StepLayout, StepRecord, StressRecord,
    TemperatureRecord, decode_blood_pressure_history, decode_ecg_history,
    decode_heart_rate_history, decode_measured_blood_pressure_history, decode_measured_history,
    decode_measured_temperature_history, decode_respiration_history, decode_sleep_history,
    decode_spo2_history, decode_step_history, decode_stress_history, decode_temperature_history,
    decode_timed_sleep_history,
};
pub use samples::{
    blood_pressure_samples, ecg_recordings, heart_rate_samples, measured_blood_pressure_samples,
    measured_heart_rate_samples, measured_spo2_samples, measured_temperature_samples,
    respiration_samples, sleep_change_samples, sleep_slot_samples, spo2_samples, step_samples,
    stress_samples, temperature_samples,
};
pub use session::{AuthMode, FitCloudSession, SessionConfig};
