//! What ZH Apricot and ZH Berry share: SEWear sub-messages and the sleep session.

mod day_slots;
mod error;
mod sewear;
mod sleep;

pub(crate) use day_slots::DaySlots;
pub(crate) use error::Error;
pub use sewear::{BatteryStatus, ChargeState};
pub(crate) use sewear::{battery_status, decode_time, nested, number, system_time_message};
pub use sleep::{SleepSession, SleepSpan};
