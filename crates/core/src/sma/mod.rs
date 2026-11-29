//! SMA smable3, the protocol behind boAt's Mercury, Primia, Wave, Lunar, Ultima, Solaris and Enigma watches.

mod commands;
mod error;
mod frame;
mod records;

pub use commands::{
    battery_request, decode_battery, decode_status, identity_create_request,
    session_create_request, set_time_request, set_time_zone_request,
};
pub use error::Error;
pub use frame::{Frame, FrameAssembler, KeyFlag, ack_frame, decode_frame, request_frame};
pub use records::{
    ActivityRecord, DeviceTime, HeartRateRecord, History, SleepMode, SleepPoint,
    decode_activity_records, decode_heart_rate_records, decode_sleep_points,
    history_delete_request, history_read_request,
};
