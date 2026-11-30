//! What ZH Apricot and ZH Berry share: SEWear sub-messages and the sleep session.

mod day_slots;
mod error;
mod live;
mod sewear;
mod sleep;

pub(crate) use day_slots::DaySlots;
pub(crate) use error::Error;
pub(crate) use live::{
    BASIC_DATA_START, BASIC_DATA_STOP, ECG_END_MEASUREMENT, ECG_REQUEST_MEASUREMENT,
    ECG_SAMPLE_RATE_HZ, EcgMessage, LiveEcg, Taken, basic_data_mode_message, ecg_command_field,
    steps_sample,
};
pub use sewear::{BatteryStatus, ChargeState};
pub(crate) use sewear::{
    battery_status, big_endian_series, decode_time, nested, number, system_time_message,
};
pub use sleep::{SleepSession, SleepSpan};
