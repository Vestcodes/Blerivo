//! SMA smable3, the protocol behind boAt's Mercury, Primia, Wave, Lunar, Ultima, Solaris and Enigma watches.

mod error;
mod frame;

pub use error::Error;
pub use frame::{Frame, FrameAssembler, KeyFlag, ack_frame, decode_frame, request_frame};
