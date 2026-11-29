//! J-Style health bands: 16-byte sum8 command frames on FFF6, replies and history records notified on FFF7.

mod bcd;
mod error;
mod frame;
mod history;
pub mod j1860;

pub use error::Error;
pub use frame::{encode_command, is_reply_to, reply_values};
pub use history::{HistoryBatch, decode_history};
