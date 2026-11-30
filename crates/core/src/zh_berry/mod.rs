//! ZH Berry: ffHZ frames over Bluetooth SPP; Berry-Ring sends the same frames over GATT 6666.

mod error;
mod frame;
mod history;
mod link;
mod live;
mod private;
mod records;
mod samples;
mod session;
mod sewear;
mod sport;
mod sync;
mod token;
mod transfer;

pub use crate::zh_common::{BatteryStatus, ChargeState, SleepSession, SleepSpan};
pub use error::Error;
pub use frame::{
    Ask, ChunkKind, Event, FileChunk, FileHeader, FileType, Frame, Initiator, Packet, StreamReader,
    encode_ask, encode_private_frame, encode_sewear_frame,
};
pub use history::{
    FitnessKind, FitnessRecordId, RecordCount, SportRecordId, UploadOutcome, UploadStatus,
    daily_id_list_command, daily_id_list_of_kind_command, daily_type_list_command,
    decode_daily_type_list, decode_fitness_id_list, decode_sport_id_list, decode_upload_status,
    delete_daily_records_command, delete_sport_records_command, request_daily_upload_command,
    request_sport_upload_command, sport_id_list_command,
};
pub use private::{
    BindStatus, Binding, DeviceIdentity, ProtocolInfo, SUPPORTED_PROTOCOL_VERSION, UserIdentity,
    Version, bind_command, bind_success_command, decode_bind_status, decode_bind_success_status,
    decode_device_identity, decode_protocol_characteristic, decode_protocol_info,
    get_protocol_command, set_user_id_command,
};
pub use records::{
    ActivityDurationDay, ActivityShare, CategoryShares, DailyActivity, FitnessRecord, HeartRateDay,
    SleepRecord, SleepType, Spo2Day, SpotSpo2, StageTotal, StandingDay, StressDay, WaterIntake,
    decode_fitness_record, find_fitness_record,
};
pub use session::{SessionConfig, Transport, ZhBerrySession};
pub use sewear::{
    CommandId, DeviceInfo, decode_battery, decode_device_info, get_battery_command,
    get_device_info_command, set_time_command, unbind_command,
};
pub use sport::{SportDataType, SportId, SportRecord, split_sport_file};
pub use token::WatchToken;
pub use transfer::{LargeFile, LargeFileReceiver};
