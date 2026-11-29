//! EastApex, the protobuf watch protocol behind boAt's Leap Call, Storm Call, Wave Call and others (service 8800).

mod error;
mod frame;

pub use error::Error;
pub use frame::{Frame, FrameAssembler, PieceSize, decode_frame, encode_frame};
