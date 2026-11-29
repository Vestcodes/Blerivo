//! What ZH Apricot and ZH Berry share: SEWear sub-messages with the same field numbers, and the sleep session.

mod error;
mod sewear;
mod sleep;

pub(crate) use error::Error;
pub use sewear::{BatteryStatus, ChargeState};
pub(crate) use sewear::{battery_status, decode_time, nested, number, system_time_message};
pub use sleep::{SleepSession, SleepSpan};
