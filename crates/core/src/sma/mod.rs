//! SMA smable3, the protocol behind boAt's Mercury, Primia, Wave, Lunar, Ultima, Solaris and Enigma watches.

mod error;
mod frame;
mod session;

pub use error::Error;
pub use frame::{Frame, FrameAssembler, KeyFlag, ack_frame, decode_frame, request_frame};
pub use session::{
    battery_request, decode_battery, decode_status, identity_create_request,
    session_create_request, set_time_request, set_time_zone_request,
};
