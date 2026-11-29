//! TouchGui TG, the NoiseFit "evolve" watch protocol (Noise Evolve 2, ColorFit Pulse 2; service 27F0 or 0AF0).

mod error;
mod frame;

pub use error::Error;
pub use frame::{
    LONG_FRAME_WRITE_LENGTH, ShortFrame, WriteChannel, decode_short_frame, encode_short_frame,
    write_channel,
};
