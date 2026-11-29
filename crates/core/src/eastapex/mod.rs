//! EastApex, the protobuf watch protocol behind boAt's Leap Call, Storm Call, Wave Call and others (service 8800).
//!
//! Requests and replies use 8801, watch events 8802 and the history upload 8803; keep one 8801 command in flight.

mod error;
mod events;
mod frame;
mod message;
mod session;
mod settings;

pub use error::Error;
pub use events::{WatchEvent, decode_event};
pub use frame::{Frame, FrameAssembler, PieceSize, decode_frame, encode_frame};
pub use session::{
    BatteryStatus, BindingState, ChargeState, HourSystem, WatchInfo, battery_request, bind_request,
    decode_battery, decode_respond, decode_watch_info, set_time_request, watch_info_request,
};
pub use settings::{
    Hand, Sex, UserProfile, set_heart_rate_interval_request, set_user_profile_request,
    stress_monitor_off_request, stress_monitor_on_request,
};
