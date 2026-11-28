//! Moyoung V2, the white-label platform behind many Fire-Boltt, Noise, Boult and Zebronics watches.

mod error;
mod frame;
mod steps;

pub use error::Error;
pub use frame::{Frame, FrameAssembler, decode_frame, encode_frame};
pub use steps::{TodayActivity, decode_today_activity};
