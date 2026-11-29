//! J-Style health bands: 16-byte sum8 command frames on FFF6, replies and history records notified on FFF7.

mod error;
mod frame;

pub use error::Error;
pub use frame::{encode_command, reply_values};
