//! SMA smable3, the protocol behind boAt's Mercury, Primia, Wave, Lunar, Ultima, Solaris and Enigma watches.

mod commands;
mod error;
mod frame;
mod link;
mod records;
mod session;
mod sleep;
mod state;
mod sync;

pub use commands::{
    BoundWatch, DeviceId, SleepAlgorithm, battery_request, decode_battery, decode_bound_watch,
    decode_status, identity_create_request, is_acknowledged_push, is_device_info,
    session_create_request, set_time_request, set_time_zone_request,
};
pub use error::Error;
pub use frame::{Frame, FrameAssembler, KeyFlag, ack_frame, decode_frame, request_frame};
pub use records::{
    ActivityRecord, BloodOxygenRecord, BloodPressureRecord, DailyTotals, DeviceTime,
    HeartRateRecord, HeartRateVariabilityRecord, History, SleepMode, SleepPoint, StressRecord,
    TemperatureRecord, decode_activity_records, decode_blood_oxygen_records,
    decode_blood_pressure_records, decode_heart_rate_records,
    decode_heart_rate_variability_records, decode_sleep_points, decode_stress_records,
    decode_temperature_records, history_delete_request, history_read_request,
};
pub use session::{Pairing, SessionConfig, SmaSession};
pub use sleep::sleep_samples;
pub use state::SyncState;
