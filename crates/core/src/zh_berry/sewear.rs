use std::fmt;

use super::Error;
use crate::protobuf::{
    Field, decode_fields, encode_bytes_field, encode_varint_field, find_bytes, find_varint,
};
use crate::time::{UnixSeconds, UtcOffset};
use crate::zh_common::{BatteryStatus, battery_status, nested, system_time_message};

const TYPE_FIELD: u32 = 1;
const ID_FIELD: u32 = 2;
const DEVICE_FIELD: u32 = 5;
const SYSTEM_TIME_FIELD: u32 = 6;
const ERROR_CODE_FIELD: u32 = 100;
const DEVICE_INFO_FIELD: u32 = 1;
const BATTERY_STATUS_FIELD: u32 = 2;
const FIRMWARE_VERSION_FIELD: u32 = 1;
const EQUIPMENT_NUMBER_FIELD: u32 = 2;
const MAC_FIELD: u32 = 3;
const SERIAL_NUMBER_FIELD: u32 = 4;
const DEVICE_INFO_BATTERY_FIELD: u32 = 5;
const NO_ERROR: u64 = 0;
const ACCOUNT: u64 = 1;
const DEVICE: u64 = 2;
const SYSTEM_TIME: u64 = 3;
const UNBIND: CommandId = CommandId::new(ACCOUNT, 7);
const GET_DEVICE_INFO: CommandId = CommandId::new(DEVICE, 0);
const GET_BATTERY: CommandId = CommandId::new(DEVICE, 1);
const SET_SYSTEM_TIME: CommandId = CommandId::new(SYSTEM_TIME, 0);

/// A SEWear command: its message type (major) and its id within that type (minor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandId {
    pub message_type: u64,
    pub id: u64,
}

impl CommandId {
    pub(super) const fn new(message_type: u64, id: u64) -> Self {
        CommandId { message_type, id }
    }
}

impl fmt::Display for CommandId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.message_type, self.id)
    }
}

/// Firmware and ids as the watch reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub firmware_version: String,
    pub equipment_number: String,
    pub mac: String,
    pub serial_number: String,
    pub battery: Option<BatteryStatus>,
}

/// The watch answers by removing the bond, so the phone should forget the device too.
pub fn unbind_command() -> Vec<u8> {
    command(UNBIND)
}

pub fn get_device_info_command() -> Vec<u8> {
    command(GET_DEVICE_INFO)
}

pub fn get_battery_command() -> Vec<u8> {
    command(GET_BATTERY)
}

/// The time and the UTC offset in quarter hours; the unexplained 12/24-hour flag is left out.
pub fn set_time_command(now: UnixSeconds, offset: UtcOffset) -> Vec<u8> {
    let mut sewear = command(SET_SYSTEM_TIME);
    encode_bytes_field(
        SYSTEM_TIME_FIELD,
        &system_time_message(now, offset),
        &mut sewear,
    );
    sewear
}

/// The vendor writes the id even when it is zero.
pub(super) fn command(id: CommandId) -> Vec<u8> {
    let mut sewear = Vec::new();
    encode_varint_field(TYPE_FIELD, id.message_type, &mut sewear);
    encode_varint_field(ID_FIELD, id.id, &mut sewear);
    sewear
}

pub fn decode_device_info(sewear: &[u8]) -> Result<DeviceInfo, Error> {
    let fields = reply_fields(sewear, GET_DEVICE_INFO)?;
    let device = nested(&fields, DEVICE_FIELD, "device")?;
    let info = nested(&device, DEVICE_INFO_FIELD, "device_info")?;
    let battery = match find_bytes(&info, DEVICE_INFO_BATTERY_FIELD) {
        Some(bytes) => Some(battery_status(&decode_fields(bytes)?)?),
        None => None,
    };
    Ok(DeviceInfo {
        firmware_version: text(&info, FIRMWARE_VERSION_FIELD),
        equipment_number: text(&info, EQUIPMENT_NUMBER_FIELD),
        mac: text(&info, MAC_FIELD),
        serial_number: text(&info, SERIAL_NUMBER_FIELD),
        battery,
    })
}

pub fn decode_battery(sewear: &[u8]) -> Result<BatteryStatus, Error> {
    let fields = reply_fields(sewear, GET_BATTERY)?;
    let device = nested(&fields, DEVICE_FIELD, "device")?;
    let battery = nested(&device, BATTERY_STATUS_FIELD, "device_battery_status")?;
    Ok(battery_status(&battery)?)
}

/// Checks the reply repeats `expected` and carries no error code; absent fields read as zero.
pub(super) fn reply_fields(sewear: &[u8], expected: CommandId) -> Result<Vec<Field<'_>>, Error> {
    let fields = decode_fields(sewear)?;
    let actual = command_id(&fields);
    if actual != expected {
        return Err(Error::UnexpectedCommand { expected, actual });
    }
    let code = find_varint(&fields, ERROR_CODE_FIELD).unwrap_or(NO_ERROR);
    if code != NO_ERROR {
        return Err(Error::DeviceError { code });
    }
    Ok(fields)
}

/// Absent fields read as zero.
pub(super) fn command_id(fields: &[Field<'_>]) -> CommandId {
    CommandId::new(
        find_varint(fields, TYPE_FIELD).unwrap_or(0),
        find_varint(fields, ID_FIELD).unwrap_or(0),
    )
}

fn text(fields: &[Field<'_>], number: u32) -> String {
    String::from_utf8_lossy(find_bytes(fields, number).unwrap_or_default()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zh_common::ChargeState;

    #[test]
    fn encodes_the_documented_unbind_device_info_and_battery_requests() {
        assert_eq!(
            (
                unbind_command(),
                get_device_info_command(),
                get_battery_command()
            ),
            (
                vec![0x08, 0x01, 0x10, 0x07],
                vec![0x08, 0x02, 0x10, 0x00],
                vec![0x08, 0x02, 0x10, 0x01]
            )
        );
    }

    #[test]
    fn sets_the_time_under_field_6_with_the_offset_in_quarter_hours() {
        assert_eq!(
            set_time_command(UnixSeconds(1_795_946_400), UtcOffset { minutes: 330 }),
            vec![
                0x08, 0x03, 0x10, 0x00, 0x32, 0x0A, 0x0A, 0x08, 0x08, 0xA0, 0xEF, 0xAF, 0xD8, 0x06,
                0x10, 0x2C
            ]
        );
    }

    #[test]
    fn decodes_the_battery_under_field_5() {
        let reply = [
            0x08, 0x02, 0x10, 0x01, 0x2A, 0x06, 0x12, 0x04, 0x08, 0x55, 0x10, 0x01,
        ];

        assert_eq!(
            decode_battery(&reply),
            Ok(BatteryStatus {
                percent: 85,
                charge: ChargeState::Charging
            })
        );
    }

    #[test]
    fn decodes_the_device_info_with_its_battery() {
        let reply = [
            0x08, 0x02, 0x10, 0x00, 0x2A, 0x1F, 0x0A, 0x1D, 0x0A, 0x05, 0x31, 0x2E, 0x32, 0x2E,
            0x33, 0x12, 0x02, 0x45, 0x31, 0x1A, 0x05, 0x41, 0x41, 0x3A, 0x42, 0x42, 0x22, 0x03,
            0x53, 0x4E, 0x39, 0x2A, 0x04, 0x08, 0x50, 0x10, 0x03,
        ];

        assert_eq!(
            decode_device_info(&reply),
            Ok(DeviceInfo {
                firmware_version: "1.2.3".into(),
                equipment_number: "E1".into(),
                mac: "AA:BB".into(),
                serial_number: "SN9".into(),
                battery: Some(BatteryStatus {
                    percent: 80,
                    charge: ChargeState::Full
                }),
            })
        );
    }

    #[test]
    fn rejects_a_reply_to_another_command() {
        assert_eq!(
            decode_battery(&[0x08, 0x02, 0x10, 0x00]),
            Err(Error::UnexpectedCommand {
                expected: GET_BATTERY,
                actual: GET_DEVICE_INFO
            })
        );
    }

    #[test]
    fn surfaces_the_watch_error_code() {
        assert_eq!(
            decode_battery(&[0x08, 0x02, 0x10, 0x01, 0xA0, 0x06, 0x03]),
            Err(Error::DeviceError { code: 3 })
        );
    }

    #[test]
    fn rejects_a_battery_reply_without_the_device_message() {
        assert_eq!(
            decode_battery(&[0x08, 0x02, 0x10, 0x01]),
            Err(Error::MissingField { field: "device" })
        );
    }
}
