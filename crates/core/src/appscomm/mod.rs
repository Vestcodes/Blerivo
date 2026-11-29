//! Appscomm, the protocol behind NoiseFit's Hybrid, ColorFit Nav and ColorFit Vision watches.

mod error;
mod fields;
mod frame;
mod session;

pub use error::Error;
pub use frame::{END_OF_COMMAND, Frame, FrameAssembler, Request, decode_frame, encode_frame};
pub use session::{
    Ack, AckStatus, LIVE_HEART_RATE, Sex, UserProfile, battery_request, bind_end_request,
    bind_start_request, check_init_request, decode_ack, decode_battery, decode_device_time,
    decode_init_state, decode_live_heart_rate, device_time_request, qr_code_bind_start_request,
    set_time_command, set_user_info_command,
};
