//! Wiiteer, the protocol behind Fire-Boltt watches paired with the Fire-Boltt Fit app.

mod error;
mod frame;

pub use error::Error;
pub use frame::{Frame, decode_frame, encode_frame};
