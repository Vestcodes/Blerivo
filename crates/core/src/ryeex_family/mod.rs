//! The transfer layer and message pieces Ryeex shares with its descendant Noise_Wear.

mod brief;
mod checksum;
mod error;
mod fields;
mod health;
mod packet;
mod samples;
mod sport;
mod transfer;

pub use brief::{BlockKey, Brief, decode_brief};
pub use checksum::{append_checksum, strip_checksum};
pub use error::Error;
pub use health::{
    HeartRate, Reading, Readings, Series, Sleep, SleepDurations, SleepSegment, Stress, Summary,
    Temperature,
};
pub use packet::{DataPacket, TransferPacket, decode_transfer_packet};
pub use sport::{
    CurvePoint, SportCurve, SportHeartRate, SportPace, SportRecord, SportTotals,
    merge_sport_records,
};
pub use transfer::{NextWrites, NumberedPackets, Reassembly};

pub(crate) use brief::block_key_query;
pub(crate) use fields::{bytes, int32, int32s, narrow, number, numbers, text};
pub(crate) use packet::{ACK_PACKET, COMMAND_PACKET, control_header};
pub(crate) use samples::{
    energy_samples, heart_rate_measurement, oxygen_measurement, reading_samples, series_samples,
    sleep_samples, step_samples, stress_samples, temperature_samples,
};
pub(crate) use transfer::packet_numbers;
