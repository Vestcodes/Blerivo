//! Appscomm, the protocol behind NoiseFit's Hybrid, ColorFit Nav and ColorFit Vision watches.

mod error;
mod frame;

pub use error::Error;
pub use frame::{END_OF_COMMAND, Frame, FrameAssembler, Request, decode_frame, encode_frame};
