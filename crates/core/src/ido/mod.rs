//! IDO V3, the VeryFit protocol behind Noise ColorFit Pro watches, NoiseFit Assist and boAt ProGear (service 0AF0).

mod bytes;
mod error;
mod long_frame;
mod session;
mod short_frame;

pub use error::Error;
pub use long_frame::{
    LongFrame, LongFrameAssembler, LongFrameError, decode_long_frame, is_long_frame_chunk,
};
pub use session::{
    BasicInfo, BatteryInfo, BatteryStatus, BindReply, ChallengeCode, basic_info_request,
    battery_info_request, bind_request, decode_basic_info, decode_battery_info, decode_bind_reply,
    decode_encrypted_auth_reply, decode_encrypted_code, encrypted_auth_request,
    encrypted_code_request, set_time_request,
};
pub use short_frame::{
    ShortFrame, WriteCharacteristic, decode_short_frame, encode_short_frame, write_characteristic,
};
