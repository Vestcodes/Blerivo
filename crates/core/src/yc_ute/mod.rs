//! YC / UTE "GloryFit", the headerless protocol behind boAt GloryFit and Crossbeats SmartFit watches.

mod error;
mod features;
mod frame;
mod session;

pub use error::Error;
pub use features::{ACCOUNT_BIND, FeatureBit, FeatureBits, HEART_RATE, REM_SLEEP, SPO2, STRESS};
pub use frame::{Channel, Command};
pub use session::{
    BindResult, bind_account_command, decode_bind_result, is_time_set, set_time_command,
};
