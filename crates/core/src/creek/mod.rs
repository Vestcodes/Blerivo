//! Creek, the protocol behind NoiseFit's "creek" watches: protobuf-lite messages behind an 11-byte packet header.

mod error;
mod frame;

pub use error::Error;
pub use frame::{
    CommandId, Message, MessageAssembler, Sequence, encode_bodiless_request, encode_request,
    packet_size, split_packets,
};
