//! KaHa native protocol, which runs most boAt watches over the Nordic UART service.

mod error;
mod frame;
mod session;

pub use error::Error;
pub use frame::{Frame, FrameReceiver, decode_frame, encode_frame};
pub use session::{
    decode_device_time, get_device_time_command, set_device_time_command, set_phone_type_command,
};
