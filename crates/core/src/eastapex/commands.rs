use std::cmp::Ordering;

use super::message::{command_frame, encode_uint, message_fields, number, text};
use super::{Error, Frame};
use crate::protobuf::{encode_bytes_field, find_varint};
use crate::time::{LocalDateTime, UtcOffset};

const RESPOND: u16 = 1;
const READ: u16 = 2;
const WATCH_INFO: u16 = 3;
const SYNC_TIME: u16 = 5;
const BINDING_OPS: u16 = 6;
const BATTERY_INFO: u16 = 9;
const FEATURES: u16 = 44;
const REQUEST_ID_FIELD: u32 = 1;
const ERROR_CODE_FIELD: u32 = 2;
const SUCCESS: u64 = 0;
const WATCH_ID_FIELD: u32 = 1;
const WATCH_TYPE_FIELD: u32 = 2;
const FIRMWARE_VERSION_FIELD: u32 = 3;
const BINDING_INFO_FIELD: u32 = 4;
const USER_ID_FIELD: u32 = 5;
const BLE_MAC_ADDRESS_FIELD: u32 = 7;
const BATTERY_STATUS_FIELD: u32 = 1;
const BATTERY_LEVEL_FIELD: u32 = 2;
const BINDING_OPS_FIELD: u32 = 1;
const BINDING_USER_ID_FIELD: u32 = 2;
const SLEEP_DATA_MERGE_MINUTES_FIELD: u32 = 4;
const BINDING_END: u64 = 2;
const SLEEP_DATA_MERGE_MINUTES: u64 = 60;
const YEAR_FIELD: u32 = 1;
const MONTH_FIELD: u32 = 2;
const DAY_FIELD: u32 = 3;
const HOUR_FIELD: u32 = 4;
const MINUTE_FIELD: u32 = 5;
const SECOND_FIELD: u32 = 6;
const HOUR_SYSTEM_FIELD: u32 = 7;
const TIME_ZONE_FIELD: u32 = 8;
const TIME_ZONE_HOUR_FIELD: u32 = 9;
const TIME_ZONE_MINUTE_FIELD: u32 = 10;
const TIME_ZONE_ZERO: u64 = 0;
const TIME_ZONE_EAST: u64 = 1;
const TIME_ZONE_WEST: u64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingState {
    Bound,
    Unbound,
    Other(u64),
}

impl From<u64> for BindingState {
    fn from(code: u64) -> Self {
        match code {
            0 => BindingState::Bound,
            1 => BindingState::Unbound,
            other => BindingState::Other(other),
        }
    }
}

/// The MAC address is kept as the watch writes it; its format is not documented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchInfo {
    pub id: String,
    pub watch_type: String,
    pub firmware_version: String,
    pub binding: BindingState,
    pub user_id: String,
    pub ble_mac_address: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeState {
    Normal,
    Charging,
    Other(u64),
}

impl From<u64> for ChargeState {
    fn from(code: u64) -> Self {
        match code {
            0 => ChargeState::Normal,
            1 => ChargeState::Charging,
            other => ChargeState::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    pub percent: u8,
    pub charge: ChargeState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HourSystem {
    TwelveHour = 0,
    TwentyFourHour = 1,
}

/// Asked after every connect: the reply says whether the watch still needs binding.
pub fn watch_info_request() -> Vec<u8> {
    read_request(WATCH_INFO)
}

pub fn battery_request() -> Vec<u8> {
    read_request(BATTERY_INFO)
}

/// The vendor app reads the feature switches after setting the clock; they are not decoded here.
pub fn features_request() -> Vec<u8> {
    read_request(FEATURES)
}

/// Whether a reply to `features_request` is well formed.
pub(super) fn check_features_reply(frame: &Frame) -> Result<(), Error> {
    message_fields(frame, FEATURES).map(|_| ())
}

fn read_request(command: u16) -> Vec<u8> {
    let mut message = Vec::new();
    encode_uint(REQUEST_ID_FIELD, u64::from(command), &mut message);
    command_frame(READ, &message)
}

/// The result of a set command; any frame on 8801 ends the pending command, so keep one in flight.
pub fn decode_respond(frame: &Frame) -> Result<(), Error> {
    let fields = message_fields(frame, RESPOND)?;
    match find_varint(&fields, ERROR_CODE_FIELD).unwrap_or(SUCCESS) {
        SUCCESS => Ok(()),
        code => Err(Error::Rejected { code }),
    }
}

pub fn decode_watch_info(frame: &Frame) -> Result<WatchInfo, Error> {
    let fields = message_fields(frame, WATCH_INFO)?;
    Ok(WatchInfo {
        id: text(&fields, WATCH_ID_FIELD),
        watch_type: text(&fields, WATCH_TYPE_FIELD),
        firmware_version: text(&fields, FIRMWARE_VERSION_FIELD),
        binding: BindingState::from(find_varint(&fields, BINDING_INFO_FIELD).unwrap_or(0)),
        user_id: text(&fields, USER_ID_FIELD),
        ble_mac_address: text(&fields, BLE_MAC_ADDRESS_FIELD),
    })
}

pub fn decode_battery(frame: &Frame) -> Result<BatteryStatus, Error> {
    let fields = message_fields(frame, BATTERY_INFO)?;
    Ok(BatteryStatus {
        percent: number(&fields, BATTERY_LEVEL_FIELD, "level")?,
        charge: ChargeState::from(find_varint(&fields, BATTERY_STATUS_FIELD).unwrap_or(0)),
    })
}

/// Sent when watch info reads unbound, with no confirmation on the watch: the MAC becomes the user id.
pub fn bind_request(mac: [u8; 6]) -> Vec<u8> {
    let user_id: String = mac.iter().map(|byte| format!("{byte:02X}")).collect();
    let mut message = Vec::new();
    encode_uint(BINDING_OPS_FIELD, BINDING_END, &mut message);
    encode_bytes_field(BINDING_USER_ID_FIELD, user_id.as_bytes(), &mut message);
    encode_uint(
        SLEEP_DATA_MERGE_MINUTES_FIELD,
        SLEEP_DATA_MERGE_MINUTES,
        &mut message,
    );
    command_frame(BINDING_OPS, &message)
}

/// Sent on every connect: local wall-clock time plus the offset as a direction, hours and minutes.
pub fn set_time_request(time: LocalDateTime, offset: UtcOffset, hours: HourSystem) -> Vec<u8> {
    let mut message = Vec::new();
    encode_uint(YEAR_FIELD, u64::from(time.year), &mut message);
    encode_uint(MONTH_FIELD, u64::from(time.month), &mut message);
    encode_uint(DAY_FIELD, u64::from(time.day), &mut message);
    encode_uint(HOUR_FIELD, u64::from(time.hour), &mut message);
    encode_uint(MINUTE_FIELD, u64::from(time.minute), &mut message);
    encode_uint(SECOND_FIELD, u64::from(time.second), &mut message);
    encode_uint(HOUR_SYSTEM_FIELD, hours as u64, &mut message);
    encode_uint(TIME_ZONE_FIELD, time_zone_direction(offset), &mut message);
    encode_uint(
        TIME_ZONE_HOUR_FIELD,
        u64::from(offset.whole_hours()),
        &mut message,
    );
    encode_uint(
        TIME_ZONE_MINUTE_FIELD,
        u64::from(offset.remaining_minutes()),
        &mut message,
    );
    command_frame(SYNC_TIME, &message)
}

fn time_zone_direction(offset: UtcOffset) -> u64 {
    match offset.minutes.cmp(&0) {
        Ordering::Equal => TIME_ZONE_ZERO,
        Ordering::Greater => TIME_ZONE_EAST,
        Ordering::Less => TIME_ZONE_WEST,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_19_30_05: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 19,
        minute: 30,
        second: 5,
    };

    fn reply(command: u16, payload: &[u8]) -> Frame {
        Frame {
            command,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn builds_the_documented_watch_info_read() {
        assert_eq!(
            watch_info_request(),
            vec![0xEA, 0x04, 0x00, 0x02, 0x00, 0x08, 0x03, 0xEF]
        );
    }

    #[test]
    fn builds_the_documented_battery_read() {
        assert_eq!(
            battery_request(),
            vec![0xEA, 0x04, 0x00, 0x02, 0x00, 0x08, 0x09, 0xEF]
        );
    }

    #[test]
    fn builds_the_documented_features_read() {
        assert_eq!(
            features_request(),
            vec![0xEA, 0x04, 0x00, 0x02, 0x00, 0x08, 0x2C, 0xEF]
        );
    }

    #[test]
    fn accepts_a_features_reply() {
        assert_eq!(check_features_reply(&reply(44, &[0x08, 0x01])), Ok(()));
    }

    #[test]
    fn reads_a_respond_without_an_error_code_as_success() {
        assert_eq!(decode_respond(&reply(1, &[0x08, 0x06])), Ok(()));
    }

    #[test]
    fn surfaces_the_respond_error_code() {
        assert_eq!(
            decode_respond(&reply(1, &[0x08, 0x06, 0x10, 0x05])),
            Err(Error::Rejected { code: 5 })
        );
    }

    #[test]
    fn decodes_the_watch_identity_and_binding_state() {
        let payload = [
            0x0A, 0x05, 0x45, 0x41, 0x2D, 0x30, 0x31, 0x12, 0x04, 0x4C, 0x45, 0x41, 0x50, 0x1A,
            0x05, 0x31, 0x2E, 0x30, 0x2E, 0x32, 0x20, 0x01, 0x3A, 0x0C, 0x41, 0x41, 0x42, 0x42,
            0x43, 0x43, 0x44, 0x44, 0x45, 0x45, 0x46, 0x46,
        ];

        assert_eq!(
            decode_watch_info(&reply(3, &payload)),
            Ok(WatchInfo {
                id: "EA-01".into(),
                watch_type: "LEAP".into(),
                firmware_version: "1.0.2".into(),
                binding: BindingState::Unbound,
                user_id: String::new(),
                ble_mac_address: "AABBCCDDEEFF".into(),
            })
        );
    }

    #[test]
    fn maps_the_other_binding_codes() {
        let states: Vec<BindingState> = [0, 2].into_iter().map(BindingState::from).collect();

        assert_eq!(states, vec![BindingState::Bound, BindingState::Other(2)]);
    }

    #[test]
    fn decodes_the_battery_level_and_charge_state() {
        assert_eq!(
            decode_battery(&reply(9, &[0x08, 0x01, 0x10, 0x55])),
            Ok(BatteryStatus {
                percent: 85,
                charge: ChargeState::Charging
            })
        );
    }

    #[test]
    fn maps_the_other_charge_codes() {
        let states: Vec<ChargeState> = [0, 2].into_iter().map(ChargeState::from).collect();

        assert_eq!(states, vec![ChargeState::Normal, ChargeState::Other(2)]);
    }

    #[test]
    fn binds_with_the_mac_as_upper_case_hex_and_the_default_sleep_merge() {
        let mac = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];

        assert_eq!(
            bind_request(mac),
            vec![
                0xEA, 0x14, 0x00, 0x06, 0x00, 0x08, 0x02, 0x12, 0x0C, 0x41, 0x41, 0x42, 0x42, 0x43,
                0x43, 0x44, 0x44, 0x45, 0x45, 0x46, 0x46, 0x20, 0x3C, 0xEF
            ]
        );
    }

    #[test]
    fn sets_the_time_east_of_greenwich() {
        let india = UtcOffset { minutes: 330 };

        assert_eq!(
            set_time_request(NOVEMBER_29_2026_19_30_05, india, HourSystem::TwentyFourHour),
            vec![
                0xEA, 0x17, 0x00, 0x05, 0x00, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x13,
                0x28, 0x1E, 0x30, 0x05, 0x38, 0x01, 0x40, 0x01, 0x48, 0x05, 0x50, 0x1E, 0xEF
            ]
        );
    }

    #[test]
    fn sets_the_time_west_of_greenwich() {
        let newfoundland = UtcOffset { minutes: -210 };

        assert_eq!(
            set_time_request(
                NOVEMBER_29_2026_19_30_05,
                newfoundland,
                HourSystem::TwentyFourHour
            ),
            vec![
                0xEA, 0x17, 0x00, 0x05, 0x00, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x13,
                0x28, 0x1E, 0x30, 0x05, 0x38, 0x01, 0x40, 0x02, 0x48, 0x03, 0x50, 0x1E, 0xEF
            ]
        );
    }

    #[test]
    fn leaves_the_zero_fields_of_utc_midnight_on_a_12_hour_clock_out() {
        let midnight = LocalDateTime {
            hour: 0,
            minute: 0,
            second: 0,
            ..NOVEMBER_29_2026_19_30_05
        };

        assert_eq!(
            set_time_request(midnight, UtcOffset { minutes: 0 }, HourSystem::TwelveHour),
            vec![
                0xEA, 0x09, 0x00, 0x05, 0x00, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0xEF
            ]
        );
    }
}
