//! QC / Oudmon ring protocol (Yawell QRing SDK), behind the boAt Smart Ring Active and other QRing rings.

mod bcd;
mod error;
mod features;
mod frame;
mod heart_rate;
mod history;
mod large_data;
mod live;
mod periodic;
mod session;
mod steps;

pub use error::Error;
pub use features::{Features, decode_features};
pub use frame::{
    CommandFrame, PAYLOAD_LENGTH, Payload, decode_command_frame, encode_command_frame,
};
pub use heart_rate::{
    HeartRateDay, LocalSeconds, decode_heart_rate_history, heart_rate_history_request,
};
pub use history::{HistoryReceiver, HistoryTransfer};
pub use large_data::{
    LargeDataAssembler, LargeDataFrame, decode_large_data_frame, encode_large_data_frame,
};
pub use live::{
    LiveMeasurement, LiveReading, decode_live_reading, start_measurement_command,
    stop_measurement_command,
};
pub use periodic::{
    PeriodicHistory, decode_periodic_history, hrv_history_request, stress_history_request,
};
pub use session::{
    Battery, battery_request, bind_command, decode_battery, decode_firmware_revision,
    set_time_command,
};
pub use steps::{StepFrame, StepRecord, decode_step_frame, steps_request};
