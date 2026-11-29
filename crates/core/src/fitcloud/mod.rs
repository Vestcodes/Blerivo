//! Topstep FitCloud, the protocol behind some Noise, boAt and Boult watches (service 01FF).

mod cipher;
mod clock;
mod device;
mod error;
mod frame;
mod live;
mod packet;
mod session;

pub use cipher::{MacAddress, SequenceId, SessionKey, UserId};
pub use clock::set_time_request;
pub use device::{
    BatteryStatus, DeviceInfo, Feature, battery_request, config_request, decode_battery,
    decode_battery_message, decode_device_info, extra_firmware_request,
};
pub use error::Error;
pub use frame::{
    BatchSize, DataFrame, FrameReceiver, Plain, Protection, Received, ack_frame, decode_frame,
    error_ack_frame, frame_writes,
};
pub use live::{
    HealthTypes, LiveReading, decode_live_reading, live_measurement_request,
    stop_live_measurement_request,
};
pub use packet::{Packet, decode_packets, encode_packet};
pub use session::{
    Sex, UserProfile, bind_request, decode_bind_result, decode_login_result, decode_unbind_result,
    login_request, sdk_functions_request, unbind_request, user_profile_request,
};
