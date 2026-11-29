//! Creek, the protocol behind NoiseFit's "creek" watches: protobuf-lite messages behind an 11-byte packet header.

mod error;
mod fields;
mod frame;
mod health;
mod session;

pub use error::Error;
pub use frame::{
    CommandId, Message, MessageAssembler, Sequence, encode_bodiless_request, encode_request,
    packet_size, split_packets,
};
pub use health::{
    HEALTH, HEALTH_SYNC, PendingSize, Record, RecordKey, SyncChunk, SyncOffset, SyncType,
    decode_health_support, decode_pending_size, decode_sync_chunk, health_support_request,
    pending_size_request, sync_end_request, sync_start_request,
};
pub use session::{
    BINDING, Battery, BatteryStatus, BindOutcome, BindReply, CONNECT_STATUS, DEVICE, DeviceInfo,
    DeviceType, FirmwareVersion, TIME, WatchTime, bind_request, decode_bind_reply,
    decode_device_info, decode_time_reply, decode_transfer_size, device_info_request,
    set_time_request, time_request, transfer_size_request, unbind_request,
};
