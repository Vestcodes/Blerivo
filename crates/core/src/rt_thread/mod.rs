//! RT-Thread PersimWear, the stack behind NoiseFit's "dfuture" watches: MCF frames carrying D2D packets with uRPC calls.

mod error;
mod link;
mod packet;

pub use error::Error;
pub use link::{LinkAssembler, LinkFrame, SPP_WRITE_SIZE, encode_link_frame};
pub use packet::{
    Packet, PacketKind, ServiceCall, decode_packet, decode_service_call, encode_request,
    encode_response,
};
