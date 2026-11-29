//! Topstep FitCloud, the protocol behind some Noise, boAt and Boult watches (service 01FF).

mod cipher;
mod error;
mod frame;
mod packet;

pub use cipher::{MacAddress, SequenceId, SessionKey, UserId};
pub use error::Error;
pub use frame::{
    BatchSize, DataFrame, FrameReceiver, Plain, Protection, Received, ack_frame, decode_frame,
    error_ack_frame, frame_writes,
};
pub use packet::{Packet, decode_packets, encode_packet};
