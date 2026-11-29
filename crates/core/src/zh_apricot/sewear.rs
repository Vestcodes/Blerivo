use super::Error;
use crate::protobuf::{Field, decode_fields, encode_bytes_field, encode_varint_field, find_varint};
use crate::time::{UnixSeconds, UtcOffset};
use crate::zh_common::{BatteryStatus, battery_status, nested, system_time_message};

const COMMAND_ID_FIELD: u32 = 1;
const BIND_ACCOUNT_FIELD: u32 = 3;
const DEVICE_FIELD: u32 = 4;
const ERROR_CODE_FIELD: u32 = 100;
const REQUEST_BINDING_STATUS_FIELD: u32 = 1;
const BATTERY_STATUS_FIELD: u32 = 2;
const NO_ERROR: u64 = 0;
const INQUIRY_BINDING_STATUS: u64 = 0x10;
const GET_BATTERY: u64 = 0x21;
const SET_SYSTEM_TIME: u64 = 0x30;
const SYSTEM_TIME_FIELD: u32 = 5;

/// Asked right after connecting: `true` means the watch already holds a user id.
pub fn inquiry_binding_status_command() -> Vec<u8> {
    command(INQUIRY_BINDING_STATUS)
}

pub fn get_battery_command() -> Vec<u8> {
    command(GET_BATTERY)
}

/// Written after every connect: the current time and the UTC offset in quarter hours.
pub fn set_time_command(now: UnixSeconds, offset: UtcOffset) -> Vec<u8> {
    let mut sewear = command(SET_SYSTEM_TIME);
    encode_bytes_field(
        SYSTEM_TIME_FIELD,
        &system_time_message(now, offset),
        &mut sewear,
    );
    sewear
}

pub(super) fn command(id: u64) -> Vec<u8> {
    let mut sewear = Vec::new();
    encode_varint_field(COMMAND_ID_FIELD, id, &mut sewear);
    sewear
}

pub fn decode_binding_status(sewear: &[u8]) -> Result<bool, Error> {
    let fields = reply_fields(sewear, INQUIRY_BINDING_STATUS)?;
    let account = nested(&fields, BIND_ACCOUNT_FIELD, "bind_account")?;
    Ok(find_varint(&account, REQUEST_BINDING_STATUS_FIELD).unwrap_or(0) != 0)
}

pub fn decode_battery(sewear: &[u8]) -> Result<BatteryStatus, Error> {
    let fields = reply_fields(sewear, GET_BATTERY)?;
    let device = nested(&fields, DEVICE_FIELD, "device")?;
    let battery = nested(&device, BATTERY_STATUS_FIELD, "device_battery_status")?;
    Ok(battery_status(&battery)?)
}

/// Checks the reply answers `expected_id` and carries no error code; proto3 omits zero values.
pub(super) fn reply_fields(sewear: &[u8], expected_id: u64) -> Result<Vec<Field<'_>>, Error> {
    let fields = decode_fields(sewear)?;
    let id = find_varint(&fields, COMMAND_ID_FIELD).unwrap_or(0);
    if id != expected_id {
        return Err(Error::UnexpectedCommand {
            expected: expected_id,
            actual: id,
        });
    }
    let code = find_varint(&fields, ERROR_CODE_FIELD).unwrap_or(NO_ERROR);
    if code != NO_ERROR {
        return Err(Error::DeviceError { code });
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protobuf;
    use crate::zh_common::ChargeState;

    #[test]
    fn encodes_requests_as_a_bare_command_id() {
        assert_eq!(
            (inquiry_binding_status_command(), get_battery_command()),
            (vec![0x08, 0x10], vec![0x08, 0x21])
        );
    }

    #[test]
    fn sets_the_time_with_the_offset_in_quarter_hours() {
        let command = set_time_command(UnixSeconds(1_795_946_400), UtcOffset { minutes: 330 });

        assert_eq!(
            command,
            vec![
                0x08, 0x30, 0x2A, 0x0A, 0x0A, 0x08, 0x08, 0xA0, 0xEF, 0xAF, 0xD8, 0x06, 0x10, 0x2C
            ]
        );
    }

    #[test]
    fn reads_a_bound_watch() {
        assert_eq!(
            decode_binding_status(&[0x08, 0x10, 0x1A, 0x02, 0x08, 0x01]),
            Ok(true)
        );
    }

    #[test]
    fn reads_an_empty_account_as_unbound() {
        assert_eq!(decode_binding_status(&[0x08, 0x10, 0x1A, 0x00]), Ok(false));
    }

    #[test]
    fn rejects_a_binding_reply_without_an_account() {
        assert_eq!(
            decode_binding_status(&[0x08, 0x10]),
            Err(Error::MissingField {
                field: "bind_account"
            })
        );
    }

    #[test]
    fn rejects_a_reply_to_another_command() {
        assert_eq!(
            decode_binding_status(&[0x08, 0x21]),
            Err(Error::UnexpectedCommand {
                expected: 0x10,
                actual: 0x21
            })
        );
    }

    #[test]
    fn surfaces_the_watch_error_code() {
        assert_eq!(
            decode_binding_status(&[0x08, 0x10, 0xA0, 0x06, 0x03]),
            Err(Error::DeviceError { code: 3 })
        );
    }

    #[test]
    fn decodes_the_battery_percentage_and_charge_state() {
        let sewear = [0x08, 0x21, 0x22, 0x06, 0x12, 0x04, 0x08, 0x55, 0x10, 0x01];

        assert_eq!(
            decode_battery(&sewear),
            Ok(BatteryStatus {
                percent: 85,
                charge: ChargeState::Charging
            })
        );
    }

    #[test]
    fn rejects_a_capacity_above_255() {
        let sewear = [0x08, 0x21, 0x22, 0x05, 0x12, 0x03, 0x08, 0xAC, 0x02];

        assert_eq!(
            decode_battery(&sewear),
            Err(Error::ValueOutOfRange {
                field: "capacity",
                value: 300
            })
        );
    }

    #[test]
    fn reports_a_malformed_protobuf() {
        assert_eq!(
            decode_battery(&[0x08]),
            Err(Error::Protobuf(protobuf::Error::Truncated))
        );
    }
}
