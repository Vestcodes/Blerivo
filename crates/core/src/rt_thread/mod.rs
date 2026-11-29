//! RT-Thread PersimWear, the stack behind NoiseFit's "dfuture" watches: MCF frames carrying D2D packets with uRPC calls.

mod error;
mod ffi;
mod link;
mod packet;
mod ubjson;

pub use error::Error;
pub use ffi::{
    DeviceProperty, FfiArgument, FfiResult, decode_device_property, decode_ffi_result,
    device_property_request, ffi_request, legacy_time_sync_request, link_up_request, ping_request,
};
pub use link::{LinkAssembler, LinkFrame, SPP_WRITE_SIZE, encode_link_frame};
pub use packet::{
    Packet, PacketKind, ServiceCall, decode_packet, decode_service_call, encode_request,
    encode_response,
};
pub use ubjson::{Ubjson, decode_ubjson, encode_ubjson};
