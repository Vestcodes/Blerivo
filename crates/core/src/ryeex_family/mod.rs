//! The transfer layer and message pieces Ryeex shares with its descendant Noise_Wear.

mod brief;
mod checksum;
mod error;
mod fields;
mod packet;
mod transfer;

pub use brief::{BlockKey, Brief, decode_brief};
pub use checksum::{append_checksum, strip_checksum};
pub use error::Error;
pub use packet::{DataPacket, TransferPacket, decode_transfer_packet};
pub use transfer::{NextWrites, NumberedPackets, Reassembly};

pub(crate) use brief::block_key_query;
pub(crate) use fields::{bytes, int32, narrow, number, numbers, text};
pub(crate) use packet::{ACK_PACKET, COMMAND_PACKET, control_header};
pub(crate) use transfer::packet_numbers;
