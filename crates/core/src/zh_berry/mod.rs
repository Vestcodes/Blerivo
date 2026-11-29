//! ZH Berry: ffHZ frames over Bluetooth SPP; Berry-Ring sends the same frames over GATT 6666.

mod error;
mod frame;
mod private;
mod sewear;

pub use crate::zh_common::{BatteryStatus, ChargeState};
pub use error::Error;
pub use frame::{
    Ask, ChunkKind, Event, FileChunk, FileHeader, FileType, Frame, Initiator, Packet, StreamReader,
    encode_ask, encode_private_frame, encode_sewear_frame,
};
pub use private::{
    BindStatus, Binding, DeviceIdentity, ProtocolInfo, SUPPORTED_PROTOCOL_VERSION, UserIdentity,
    Version, bind_command, bind_success_command, decode_bind_status, decode_bind_success_status,
    decode_device_identity, decode_protocol_info, get_protocol_command, set_user_id_command,
};
pub use sewear::{
    CommandId, DeviceInfo, decode_battery, decode_device_info, get_battery_command,
    get_device_info_command, set_time_command, unbind_command,
};
