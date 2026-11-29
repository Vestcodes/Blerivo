//! Ryeex Wear (NoiseFit sdk_type "ryeex"): proto2 RbpMsg transfers on service B167, Mi-IO login on FE95.

mod auth;
mod calls;
mod cipher;
mod clock;
mod device;
mod error;
mod events;
mod health;
mod history;
mod link;
mod message;
mod packet;
mod properties;
mod samples;
mod session;
mod sport;
mod state;
mod sync;
mod transfer;

pub use auth::{
    LoginKey, MacAddress, check_register_answer, login_session_start, register_session_end,
    register_session_start, register_token,
};
pub use cipher::{Token, seal_open, unseal_open};
pub use clock::{TimeParam, set_time_param};
pub use device::{
    Activation, BindAck, BindFlags, DeviceCredential, DeviceFeature, DeviceIdentity, DeviceInfo,
    DeviceLimits, DeviceRunState, DeviceStatus, FeatureSupport, FeatureType, UploadData,
    bind_ack_start, bind_failed, bind_succeeded, decode_bind_ack_result, decode_device_credential,
    decode_device_info, decode_device_run_state, decode_device_status, decode_feature_capability,
    get_device_credential, get_device_info, get_device_run_state, get_device_status,
    get_feature_capability, set_phone_app_info, unbind,
};
pub use error::Error;
pub use events::{
    Heartbeat, SportEvent, SportUpdate, answer_sport_update, decode_heartbeat, decode_sport_event,
};
pub use health::{HealthData, HealthRecord, decode_health_results};
pub use history::{
    fetch_brief, fetch_health_file, fetch_sport_file, fetch_today_health, finalize_upload,
};
pub use message::{
    Channel, Cmd, Message, MessageKind, MessageSession, PartLength, Request, ResponseCode,
    decode_message, failure_response, join_parts, success_response, value_response,
};
pub use packet::{
    Ack, AckCode, CommandKind, CommandPacket, Packet, TransferSession, decode_packet,
    disconnect_notice,
};
pub use properties::{
    ActivitySnapshot, Battery, BodyTemperature, ConfiguredTimeZone, Gender, HeartRateAlert,
    HeartRateLimits, HourFormat, LastReading, UserConfig, decode_activity_snapshot,
    decode_battery_result, decode_heart_rate_alert_result, decode_user_config_result,
    disable_auto_stress, disable_heart_rate_alert, enable_auto_stress, enable_heart_rate_alert,
    read_activity_snapshot, read_battery, read_heart_rate_alert, read_user_config,
    set_calorie_goal, set_distance_goal, set_gender, set_height, set_hour_format, set_step_goal,
    set_weight,
};
pub use samples::health_samples;
pub use session::{NewBind, Pairing, PhoneZone, RyeexSession, SessionConfig};
pub use sport::{SportRecord, decode_sport_result};
pub use state::{from_saved_state, to_saved_state};
pub use transfer::{ChunkSize, IncomingTransfer, OutgoingTransfer};

pub use crate::ryeex_family::{
    BlockKey, Brief, CurvePoint, DataPacket, HeartRate, NextWrites, Reading, Readings, Series,
    Sleep, SleepDurations, SleepSegment, SportCurve, SportHeartRate, SportPace, SportTotals,
    Stress, Summary, Temperature, decode_brief, merge_sport_records,
};
