//! ZH Apricot, the protobuf watch protocol behind many Noise watches (service 16186F00).

mod bind;
mod ecg;
mod error;
mod history;
mod link;
mod live;
mod packet;
mod records;
mod samples;
mod session;
mod sewear;
mod sync;
mod vitals;

pub use crate::zh_common::{BatteryStatus, ChargeState, SleepSession, SleepSpan};
pub use bind::{
    WatchToken, bind_check_command, bind_result_command, decode_bind_check, decode_verify_result,
    verify_user_number_command,
};
pub use ecg::EcgUploadReply;
pub use error::Error;
pub use history::{
    FitnessKind, FitnessRecordId, confirm_fitness_record_command, decode_fitness_id_list,
    fitness_id_list_command, request_fitness_record_command,
};
pub use packet::{
    ControlFrame, DEFAULT_PACKET_SIZE, READY_FRAME, RECEIVED_FRAME, TransferEvent,
    TransferReceiver, command_writes, decode_control_frame,
};
pub use records::{DailyActivity, FitnessRecord, HeartRateDay, decode_fitness_record};
pub use session::{Pairing, SessionConfig, ZhApricotSession};
pub use sewear::{
    decode_battery, decode_binding_status, decode_packet_size, get_battery_command,
    inquiry_binding_status_command, mtu_request_command, set_time_command,
};
pub use vitals::{
    ContinuousSpo2Day, RespiratoryRateDay, SleepHrv, SpotMeasurement, StressDay, TemperatureDay,
    heart_rate_spot_samples, spo2_spot_samples, stress_spot_samples,
};
