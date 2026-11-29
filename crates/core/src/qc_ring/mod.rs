//! QC / Oudmon ring protocol (Yawell QRing SDK), behind the boAt Smart Ring Active and other QRing rings.

mod bcd;
mod error;
mod features;
mod frame;
mod large_data;
mod session;

pub use error::Error;
pub use features::{Features, decode_features};
pub use frame::{
    CommandFrame, PAYLOAD_LENGTH, Payload, decode_command_frame, encode_command_frame,
};
pub use large_data::{
    LargeDataAssembler, LargeDataFrame, decode_large_data_frame, encode_large_data_frame,
};
pub use session::{
    Battery, battery_request, bind_command, decode_battery, decode_firmware_revision,
    set_time_command,
};
