//! Noise_Wear, Noise's own watch protocol (NoiseFit SDK `com.noise.wear`): characteristic B901 of service B167.

mod bind;
mod call;
mod cipher;
mod clock;
mod error;
mod health;
mod history;
mod link;
mod message;
mod packet;
mod payload;
mod properties;
mod samples;
mod session;
mod sport;
mod stream;
mod sync;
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
pub use health::{Activity, ActivityData, Energy, decode_health_result};
pub use history::{delete_fitness_data, fetch_fitness_brief, fetch_health_data, fetch_sport_data};
pub use link::SessionNumbers;
pub use message::{
    Cmd, Message, MessageKind, MessageSession, Request, ResponseCode, decode_message, join_parts,
    success_response,
};
pub use packet::{
    Ack, AckCode, CommandPacket, ControlEvent, Format, Packet, TransferSession, decode_packet,
};
pub use payload::{Plain, Protection, SealedMessage, seal};
pub use properties::{
    Battery, Gender, Goals, HeartRateLimits, LastCharge, PublishedProperty, UserProfile,
    decode_battery_result, decode_property_publish, disable_auto_stress, disable_heart_rate_alert,
    enable_auto_stress, enable_heart_rate_alert, monitor_real_time_data, read_battery, set_goals,
    set_user_profile,
};
pub use samples::activity_samples;
pub use session::{NoiseWearSession, Pairing, SessionConfig};
pub use sport::{SportRecord, decode_sport_result};
pub use transfer::{ChunkSize, IncomingTransfer, OutgoingTransfer};

pub use crate::ryeex_family::{
    BlockKey, Brief, CurvePoint, DataPacket, HeartRate, NextWrites, Reading, Readings, Series,
    Sleep, SleepDurations, SleepSegment, SportCurve, SportHeartRate, SportPace, SportTotals,
    Stress, Summary, Temperature, decode_brief, merge_sport_records,
};
