//! KaHa native protocol, which runs most boAt watches over the Nordic UART service.

mod error;
mod frame;

pub use error::Error;
pub use frame::{Frame, FrameReceiver, decode_frame, encode_frame};
