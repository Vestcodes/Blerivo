//! Noise_Wear, Noise's own watch protocol (NoiseFit SDK `com.noise.wear`): characteristic B901 of service B167.

mod cipher;
mod error;
mod packet;
mod payload;
mod transfer;

pub use cipher::{AppKeyPair, PairingKey};
pub use error::Error;
pub use packet::{
    Ack, AckCode, CommandPacket, ControlEvent, DataPacket, Format, Packet, TransferSession,
    decode_packet,
};
pub use payload::{Plain, Protection, SealedMessage, seal};
pub use transfer::{ChunkSize, IncomingTransfer, NextWrites, OutgoingTransfer};
