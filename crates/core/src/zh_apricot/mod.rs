//! ZH Apricot, the protobuf watch protocol behind many Noise watches (service 16186F00).

mod error;
mod packet;
mod sewear;

pub use error::Error;
pub use packet::{
    ControlFrame, DEFAULT_PACKET_SIZE, READY_FRAME, RECEIVED_FRAME, TransferEvent,
    TransferReceiver, command_writes, decode_control_frame,
};
pub use sewear::{
    BatteryStatus, ChargeState, decode_battery, decode_binding_status, get_battery_command,
    inquiry_binding_status_command, set_time_command,
};
