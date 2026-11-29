//! QC / Oudmon ring protocol (Yawell QRing SDK), behind the boAt Smart Ring Active and other QRing rings.

mod error;
mod frame;
mod large_data;

pub use error::Error;
pub use frame::{
    CommandFrame, PAYLOAD_LENGTH, Payload, decode_command_frame, encode_command_frame,
};
pub use large_data::{
    LargeDataAssembler, LargeDataFrame, decode_large_data_frame, encode_large_data_frame,
};
