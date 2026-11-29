//! Moyoung V2, the white-label platform behind many Fire-Boltt, Noise, Boult and Zebronics watches.

mod bind;
mod clock;
mod device;
mod error;
mod frame;
mod heart_rate;
mod parts;
mod settings;
mod sleep;
mod spo2;
mod steps;

pub use bind::{
    BindId, BindState, bind_command, bound_vibration_command, decode_bind_state,
    remove_bond_command,
};
pub use clock::{WallClockSeconds, set_time_command, set_time_zone_command};
pub use device::{
    DeviceInfo, ProtocolVersion, decode_device_info, dfu_status_request, firmware_version_request,
    protocol_version, protocol_version_request,
};
pub use error::Error;
pub use frame::{Frame, FrameAssembler, decode_frame, encode_frame};
pub use heart_rate::{day_heart_rates, decode_timed_heart_rate, timed_heart_rate_request};
pub use parts::DayPart;
pub use settings::{
    FunctionMenu, Gender, TimeSystem, UserInfo, decode_function_menu, set_step_goal_command,
    set_time_system_command, set_user_info_command, support_function_request,
};
pub use sleep::{SleepRecord, decode_sleep_records, sleep_samples, sleep_today_request};
pub use spo2::{Spo2Reading, decode_spo2_result, spo2_measurement_start, spo2_measurement_stop};
pub use steps::{ActivityTotals, decode_today_activity};
