//! TouchGui TG, the NoiseFit "evolve" watch protocol (Noise Evolve 2, ColorFit Pulse 2; service 27F0 or 0AF0).

mod bytes;
mod device;
mod error;
mod frame;
mod session;

pub use device::{
    BatteryInfo, DeviceInfo, FeatureCode, FunctionTable, RealtimeData, VersionInfo,
    battery_info_request, decode_battery_info, decode_device_info, decode_realtime_data,
    decode_version_info, device_info_request, extended_function_table_request,
    function_table_request, realtime_data_request, version_info_request,
};
pub use error::Error;
pub use frame::{
    LONG_FRAME_WRITE_LENGTH, ShortFrame, WriteChannel, decode_short_frame, encode_short_frame,
    write_channel,
};
pub use session::{
    BindOutcome, BindRandom, BindResult, Gender, UserProfile, bind_request, decode_bind_result,
    set_time_request, set_user_profile_request, set_v3_time_request, unbind_request,
};
