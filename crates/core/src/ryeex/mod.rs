//! Ryeex Wear (NoiseFit sdk_type "ryeex"): proto2 RbpMsg transfers on service B167, Mi-IO login on FE95.

mod auth;
mod cipher;
mod error;
mod packet;
mod transfer;

pub use auth::{
    LoginKey, MacAddress, check_register_answer, login_session_start, register_session_end,
    register_session_start, register_token,
};
pub use cipher::{Token, seal_open, unseal_open};
pub use error::Error;
pub use packet::{
    Ack, AckCode, CommandKind, CommandPacket, Packet, TransferSession, decode_packet,
    disconnect_notice,
};
pub use transfer::{ChunkSize, IncomingTransfer, OutgoingTransfer};

pub use crate::ryeex_family::{DataPacket, NextWrites};
