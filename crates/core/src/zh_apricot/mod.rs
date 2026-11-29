//! ZH Apricot, the protobuf watch protocol behind many Noise watches (service 16186F00).

mod error;
mod packet;

pub use error::Error;
pub use packet::{
    ControlFrame, DEFAULT_PACKET_SIZE, READY_FRAME, RECEIVED_FRAME, TransferEvent,
    TransferReceiver, command_writes, decode_control_frame,
};
