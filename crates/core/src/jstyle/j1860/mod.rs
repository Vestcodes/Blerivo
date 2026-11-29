//! J-Style 1860 (boAt Wanderer, advertised "GPSfit Pro 1860" or "WANDERER") as blesdk1860 drives it; no bond or PIN.

mod session;

pub use session::{
    FirmwareVersion, Sex, UserProfile, decode_battery, decode_device_time, decode_firmware_version,
    get_battery_command, get_device_time_command, get_firmware_version_command, set_time_command,
    set_user_command,
};
