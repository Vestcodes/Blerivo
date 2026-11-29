//! Noise_Wear, Noise's own watch protocol (NoiseFit SDK `com.noise.wear`): characteristic B901 of service B167.

mod bind;
mod cipher;
mod clock;
mod error;
mod message;
mod packet;
mod payload;
mod transfer;

pub use bind::{
    BindDecision, BindState, BindStatus, DeviceIdentity, DeviceLimits, DeviceStatus, Feature,
    bind_result, cancel_request_bind, check_device_token, decode_bind_ack,
    decode_device_public_key, decode_device_status, exchange_public_key, get_device_status,
    request_bind, reset_device, verify_token,
};
pub use cipher::{AppKeyPair, PairingKey};
pub use clock::{ClockTime, HourFormat, TimeZone, set_clock_time, sync_runtime};
pub use error::Error;
pub use message::{
    Cmd, Message, MessageKind, MessageSession, Request, ResponseCode, decode_message, join_parts,
    success_response,
};
pub use packet::{
    Ack, AckCode, CommandPacket, ControlEvent, DataPacket, Format, Packet, TransferSession,
    decode_packet,
};
pub use payload::{Plain, Protection, SealedMessage, seal};
pub use transfer::{ChunkSize, IncomingTransfer, NextWrites, OutgoingTransfer};
