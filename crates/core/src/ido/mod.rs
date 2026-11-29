//! IDO V3, the VeryFit protocol behind Noise ColorFit Pro watches, NoiseFit Assist and boAt ProGear (service 0AF0).

mod long_frame;

pub use long_frame::{
    LongFrame, LongFrameAssembler, LongFrameError, decode_long_frame, is_long_frame_chunk,
};
