//! ZH Berry: ffHZ frames over Bluetooth SPP; Berry-Ring sends the same frames over GATT 6666.

mod error;
mod frame;

pub use error::Error;
pub use frame::{
    Ask, ChunkKind, Event, FileChunk, FileHeader, FileType, Frame, Initiator, Packet, StreamReader,
    encode_ask, encode_private_frame, encode_sewear_frame,
};
