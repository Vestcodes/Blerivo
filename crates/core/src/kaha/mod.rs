//! KaHa native protocol, which runs most boAt watches over the Nordic UART service.

mod activity;
mod error;
mod frame;
mod heart_rate;
mod history;
mod live;
mod session;
mod sleep;
mod steps;
mod sync;
mod system;
mod vitals;

pub use activity::{
    IntervalSeries, calorie_day_request, decode_interval_series, distance_day_request,
    distance_samples, energy_samples,
};
pub use error::Error;
pub use frame::{Frame, FrameReceiver, decode_frame, encode_frame};
pub use heart_rate::{
    decode_blood_pressure_history, decode_heart_rate_history, heart_rate_history_request,
};
pub use session::{KahaSession, PhoneTypeCommand, SessionConfig};
pub use sleep::{SleepSpan, decode_sleep_window, sleep_window_request, sleep_window_samples};
pub use steps::{
    TodaySteps, decode_five_minute_steps, decode_today_steps, five_minute_steps_request,
    today_steps_request,
};
pub use sync::{History, HistoryDays};
pub use system::{
    decode_device_time, get_device_time_command, set_device_time_command, set_phone_type_command,
};
pub use vitals::{
    StressRecord, decode_skin_temperature_history, decode_spo2_history, decode_stress_history,
    hrv_samples, skin_temperature_history_request, spo2_history_request, stress_history_request,
    stress_samples,
};
