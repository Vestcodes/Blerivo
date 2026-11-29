//! Ryeex Wear (NoiseFit sdk_type "ryeex"): proto2 RbpMsg transfers on service B167, Mi-IO login on FE95.

mod auth;
mod cipher;
mod device;
mod error;
mod message;
mod packet;
mod transfer;

pub use auth::{
    LoginKey, MacAddress, check_register_answer, login_session_start, register_session_end,
    register_session_start, register_token,
};
pub use cipher::{Token, seal_open, unseal_open};
pub use device::{
    Activation, BindAck, BindFlags, DeviceCredential, DeviceFeature, DeviceIdentity, DeviceInfo,
    DeviceLimits, DeviceRunState, DeviceStatus, FeatureSupport, FeatureType, UploadData,
    bind_ack_start, bind_failed, bind_succeeded, decode_bind_ack_result, decode_device_credential,
    decode_device_info, decode_device_run_state, decode_device_status, decode_feature_capability,
    get_device_credential, get_device_info, get_device_run_state, get_device_status,
    get_feature_capability, set_phone_app_info, unbind,
};
pub use error::Error;
pub use message::{
    Channel, Cmd, Message, MessageKind, MessageSession, PartLength, Request, ResponseCode,
    decode_message, failure_response, join_parts, success_response, value_response,
};
pub use packet::{
    Ack, AckCode, CommandKind, CommandPacket, Packet, TransferSession, decode_packet,
    disconnect_notice,
};
pub use transfer::{ChunkSize, IncomingTransfer, OutgoingTransfer};

pub use crate::ryeex_family::{DataPacket, NextWrites};
