//! IDO V3, the VeryFit protocol behind Noise ColorFit Pro watches, NoiseFit Assist and boAt ProGear (service 0AF0).

mod error;
mod long_frame;
mod short_frame;

pub use error::Error;
pub use long_frame::{
    LongFrame, LongFrameAssembler, LongFrameError, decode_long_frame, is_long_frame_chunk,
};
pub use short_frame::{
    ShortFrame, WriteCharacteristic, decode_short_frame, encode_short_frame, write_characteristic,
};
