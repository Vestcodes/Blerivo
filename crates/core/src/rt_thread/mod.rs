//! RT-Thread PersimWear, the stack behind NoiseFit's "dfuture" watches: MCF frames carrying D2D packets with uRPC calls.

mod channel;
mod delivery;
mod error;
mod ffi;
mod handshake;
mod history;
mod intents;
mod json;
mod link;
mod live;
mod packet;
mod services;
mod session;
mod state;
mod tsdb;
mod ubjson;

pub use error::Error;
pub use ffi::{
    DeviceProperty, FfiArgument, FfiResult, decode_device_property, decode_ffi_result,
    device_property_request, ffi_request, legacy_time_sync_request, link_up_request, ping_request,
};
pub use history::HistoryStart;
pub use intents::{
    AppMessage, ChargeState, WatchApp, WatchEvent, WatchMessage, WatchMessageAssembler,
    app_message_request, app_message_slices, decode_slice_delivery, message_received_response,
    slice_kept_response, watch_event,
};
pub use link::{LinkAssembler, LinkFrame, SPP_WRITE_SIZE, encode_link_frame};
pub use packet::{
    Packet, PacketKind, ServiceCall, decode_packet, decode_service_call, encode_request,
    encode_response,
};
pub use services::{
    DeviceIdentity, MonitoringSwitch, Sex, UnitSystem, UserProfile, decode_device_identity,
    decode_firmware_version, decode_resting_heart_rate, device_identity_request,
    firmware_version_request, link_up_2_request, store_clock_request, store_monitoring_request,
    store_units_request, store_user_profile_request, time_sync_request, today_heart_rate_request,
};
pub use session::{RtThreadSession, SessionConfig};
pub use state::SyncCheckpoint;
pub use tsdb::{
    MotionMinutes, SleepChange, SleepSession, StressReading, TimeSeries, TsdbPage, TsdbQuery,
    TsdbRecord, WorkoutSummary, decode_motion, decode_sleep, decode_stress, decode_tsdb_count,
    decode_tsdb_page, decode_workout, heart_rate_samples, motion_samples, sleep_samples,
    spo2_samples, stress_samples, tsdb_count_request, tsdb_query_request,
};
pub use ubjson::{Ubjson, decode_ubjson, encode_ubjson};
