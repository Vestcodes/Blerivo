use super::fields::{
    INQUIRE, OPERATE_FIELD, SET, optional_message, optional_number, required_number,
};
use super::{CommandId, Error, Sequence, encode_bodiless_request, encode_request};
use crate::protobuf::{decode_fields, encode_bytes_field, encode_varint_field, find_bytes};
use crate::time::{LocalDateTime, UnixSeconds, UtcOffset};

pub const DEVICE: CommandId = CommandId { cmd: 1, key: 0 };
pub const TIME: CommandId = CommandId { cmd: 2, key: 0 };
pub const BINDING: CommandId = CommandId { cmd: 5, key: 0 };
pub const CONNECT_STATUS: CommandId = CommandId { cmd: 34, key: 0 };

const DEVICE_ID_FIELD: u32 = 1;
const MAJOR_VERSION_FIELD: u32 = 2;
const MINOR_VERSION_FIELD: u32 = 3;
const MICRO_VERSION_FIELD: u32 = 4;
const DEVICE_TYPE_FIELD: u32 = 8;
const MAC_ADDRESS_FIELD: u32 = 9;
const BATTERY_FIELD: u32 = 11;
const BATTERY_STATUS_FIELD: u32 = 2;
const BATTERY_LEVEL_FIELD: u32 = 3;
const TIME_FIELD: u32 = 2;
const YEAR_FIELD: u32 = 1;
const MONTH_FIELD: u32 = 2;
const DAY_FIELD: u32 = 3;
const HOUR_FIELD: u32 = 4;
const MINUTE_FIELD: u32 = 5;
const SECOND_FIELD: u32 = 6;
const WEEKDAY_FIELD: u32 = 7;
const UTC_TIME_FIELD: u32 = 8;
const TIME_ZONE_FIELD: u32 = 9;
const WEST_OF_UTC_BASE_MINUTES: u64 = 720;
const BIND_METHOD_FIELD: u32 = 1;
const BIND_FLAG_FIELD: u32 = 2;
const BIND_PHONE_FIELD: u32 = 3;
const USER_ID_FIELD: u32 = 4;
const PAIRING_CODE_FIELD: u32 = 4;
const TRANSFER_SIZE_FIELD: u32 = 2;
const BIND_NORMAL: u64 = 1;
const BIND_REMOVE: u64 = 2;
const ANDROID: u64 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceType {
    Watch,
    Band,
    Ring,
    Other(u64),
}

impl From<u64> for DeviceType {
    fn from(code: u64) -> Self {
        match code {
            0 => DeviceType::Watch,
            1 => DeviceType::Band,
            2 => DeviceType::Ring,
            other => DeviceType::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStatus {
    Normal,
    Charging,
    Full,
    Low,
    Other(u64),
}

impl From<u64> for BatteryStatus {
    fn from(code: u64) -> Self {
        match code {
            0 => BatteryStatus::Normal,
            1 => BatteryStatus::Charging,
            2 => BatteryStatus::Full,
            3 => BatteryStatus::Low,
            other => BatteryStatus::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub level_percent: Option<u8>,
    pub status: Option<BatteryStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareVersion {
    pub major: u32,
    pub minor: u32,
    pub micro: u32,
}

/// The parts of the device info reply the facts name with a meaning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub device_id: Option<u32>,
    pub firmware: FirmwareVersion,
    pub device_type: Option<DeviceType>,
    pub mac_address: Option<Vec<u8>>,
    pub battery: Option<Battery>,
}

/// The watch clock: wall-clock fields plus the epoch seconds it keeps beside them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchTime {
    pub local: LocalDateTime,
    pub utc: Option<UnixSeconds>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindOutcome {
    Requested,
    Failed,
    Succeeded,
    AlreadyBound,
    SaveData,
    Account,
    NeedsCharging,
    Other(u64),
}

impl From<u64> for BindOutcome {
    fn from(code: u64) -> Self {
        match code {
            0 => BindOutcome::Requested,
            1 => BindOutcome::Failed,
            2 => BindOutcome::Succeeded,
            3 => BindOutcome::AlreadyBound,
            4 => BindOutcome::SaveData,
            5 => BindOutcome::Account,
            6 => BindOutcome::NeedsCharging,
            other => BindOutcome::Other(other),
        }
    }
}

/// `pairing_code` comes only from watches that bind with a code the user confirms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindReply {
    pub outcome: BindOutcome,
    pub pairing_code: Option<Vec<u8>>,
}

pub fn device_info_request(sequence: Sequence) -> Vec<u8> {
    encode_bodiless_request(sequence, DEVICE)
}

/// The local clock, its weekday from 0 for Monday, the epoch seconds and the offset in force.
pub fn set_time_request(sequence: Sequence, time: WatchTime, offset: UtcOffset) -> Vec<u8> {
    let weekday = time.local.date().weekday().days_from_monday();
    let mut clock = Vec::new();
    encode_varint_field(YEAR_FIELD, u64::from(time.local.year), &mut clock);
    encode_varint_field(MONTH_FIELD, u64::from(time.local.month), &mut clock);
    encode_varint_field(DAY_FIELD, u64::from(time.local.day), &mut clock);
    encode_varint_field(HOUR_FIELD, u64::from(time.local.hour), &mut clock);
    encode_varint_field(MINUTE_FIELD, u64::from(time.local.minute), &mut clock);
    encode_varint_field(SECOND_FIELD, u64::from(time.local.second), &mut clock);
    encode_varint_field(WEEKDAY_FIELD, u64::from(weekday), &mut clock);
    if let Some(utc) = time.utc {
        encode_varint_field(UTC_TIME_FIELD, u64::from(utc.0), &mut clock);
    }
    encode_varint_field(TIME_ZONE_FIELD, time_zone_minutes(offset), &mut clock);
    let mut body = Vec::new();
    encode_varint_field(OPERATE_FIELD, SET, &mut body);
    encode_bytes_field(TIME_FIELD, &clock, &mut body);
    request(sequence, TIME, &body)
}

/// Minutes east of UTC as they are; minutes west as 720 plus their size.
fn time_zone_minutes(offset: UtcOffset) -> u64 {
    let minutes = u64::from(offset.minutes.unsigned_abs());
    if offset.is_negative() {
        WEST_OF_UTC_BASE_MINUTES + minutes
    } else {
        minutes
    }
}

pub fn time_request(sequence: Sequence) -> Vec<u8> {
    inquiry(sequence, TIME)
}

/// Binds as an Android phone with the app's user id, which the watch keeps.
pub fn bind_request(sequence: Sequence, user_id: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    encode_varint_field(BIND_METHOD_FIELD, BIND_NORMAL, &mut body);
    encode_varint_field(BIND_PHONE_FIELD, ANDROID, &mut body);
    encode_bytes_field(USER_ID_FIELD, user_id, &mut body);
    request(sequence, BINDING, &body)
}

pub fn unbind_request(sequence: Sequence) -> Vec<u8> {
    let mut body = Vec::new();
    encode_varint_field(BIND_METHOD_FIELD, BIND_REMOVE, &mut body);
    request(sequence, BINDING, &body)
}

/// Asks for the transfer size that `packet_size` turns into a packet length.
pub fn transfer_size_request(sequence: Sequence) -> Vec<u8> {
    inquiry(sequence, CONNECT_STATUS)
}

pub(super) fn inquiry(sequence: Sequence, command: CommandId) -> Vec<u8> {
    let mut body = Vec::new();
    encode_varint_field(OPERATE_FIELD, INQUIRE, &mut body);
    request(sequence, command, &body)
}

pub(super) fn request(sequence: Sequence, command: CommandId, body: &[u8]) -> Vec<u8> {
    encode_request(sequence, command, body).expect("a command body always fits a frame")
}

pub fn decode_device_info(payload: &[u8]) -> Result<DeviceInfo, Error> {
    let fields = decode_fields(payload)?;
    let battery = optional_message(&fields, BATTERY_FIELD)?
        .map(|battery| -> Result<Battery, Error> {
            Ok(Battery {
                level_percent: optional_number(&battery, BATTERY_LEVEL_FIELD)?,
                status: optional_number::<u64>(&battery, BATTERY_STATUS_FIELD)?
                    .map(BatteryStatus::from),
            })
        })
        .transpose()?;
    Ok(DeviceInfo {
        device_id: optional_number(&fields, DEVICE_ID_FIELD)?,
        firmware: FirmwareVersion {
            major: optional_number(&fields, MAJOR_VERSION_FIELD)?.unwrap_or(0),
            minor: optional_number(&fields, MINOR_VERSION_FIELD)?.unwrap_or(0),
            micro: optional_number(&fields, MICRO_VERSION_FIELD)?.unwrap_or(0),
        },
        device_type: optional_number::<u64>(&fields, DEVICE_TYPE_FIELD)?.map(DeviceType::from),
        mac_address: find_bytes(&fields, MAC_ADDRESS_FIELD).map(<[u8]>::to_vec),
        battery,
    })
}

pub fn decode_time_reply(payload: &[u8]) -> Result<WatchTime, Error> {
    let fields = decode_fields(payload)?;
    let clock =
        optional_message(&fields, TIME_FIELD)?.ok_or(Error::MissingField { number: TIME_FIELD })?;
    Ok(WatchTime {
        local: LocalDateTime {
            year: required_number(&clock, YEAR_FIELD)?,
            month: required_number(&clock, MONTH_FIELD)?,
            day: required_number(&clock, DAY_FIELD)?,
            hour: required_number(&clock, HOUR_FIELD)?,
            minute: required_number(&clock, MINUTE_FIELD)?,
            second: required_number(&clock, SECOND_FIELD)?,
        },
        utc: optional_number(&clock, UTC_TIME_FIELD)?.map(UnixSeconds),
    })
}

pub fn decode_bind_reply(payload: &[u8]) -> Result<BindReply, Error> {
    let fields = decode_fields(payload)?;
    Ok(BindReply {
        outcome: BindOutcome::from(required_number::<u64>(&fields, BIND_FLAG_FIELD)?),
        pairing_code: find_bytes(&fields, PAIRING_CODE_FIELD).map(<[u8]>::to_vec),
    })
}

pub fn decode_transfer_size(payload: &[u8]) -> Result<u32, Error> {
    let fields = decode_fields(payload)?;
    required_number(&fields, TRANSFER_SIZE_FIELD)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY_START: usize = 11;
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const SET_TIME_BODY: [u8; 28] = [
        0x08, 0x02, 0x12, 0x18, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x0E, 0x28, 0x05,
        0x30, 0x1E, 0x38, 0x06, 0x40, 0x80, 0xB7, 0xAF, 0xD8, 0x06, 0x48, 0xCA, 0x02,
    ];
    const NOVEMBER_29_2026: WatchTime = WatchTime {
        local: LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 14,
            minute: 5,
            second: 30,
        },
        utc: Some(UnixSeconds(1_795_939_200)),
    };

    #[test]
    fn sets_the_time_with_its_weekday_epoch_seconds_and_east_offset() {
        assert_eq!(
            set_time_request(Sequence::default(), NOVEMBER_29_2026, INDIA)[BODY_START..],
            SET_TIME_BODY
        );
    }

    #[test]
    fn sends_an_offset_west_of_utc_as_720_plus_its_minutes() {
        let eastern_us = UtcOffset { minutes: -300 };
        let frame = set_time_request(Sequence::default(), NOVEMBER_29_2026, eastern_us);

        assert_eq!(frame[frame.len() - 3..], [0x48, 0xFC, 0x07]);
    }

    #[test]
    fn heads_the_set_time_request_with_the_time_command() {
        assert_eq!(
            set_time_request(Sequence::default(), NOVEMBER_29_2026, INDIA)[..BODY_START],
            [
                0xC1, 0x00, 0x01, 0x01, 0x00, 0x02, 0x27, 0x00, 0x00, 0x00, 0x00
            ]
        );
    }

    #[test]
    fn builds_the_inquiries_and_bind_bodies() {
        let bodies: Vec<Vec<u8>> = [
            time_request(Sequence::default()),
            transfer_size_request(Sequence::default()),
            bind_request(Sequence::default(), b"u42"),
            unbind_request(Sequence::default()),
        ]
        .into_iter()
        .map(|frame| frame[BODY_START..].to_vec())
        .collect();

        assert_eq!(
            bodies,
            vec![
                vec![0x08, 0x01],
                vec![0x08, 0x01],
                vec![0x08, 0x01, 0x18, 0x00, 0x22, 0x03, 0x75, 0x34, 0x32],
                vec![0x08, 0x02],
            ]
        );
    }

    #[test]
    fn sends_the_transfer_size_inquiry_as_connect_status() {
        assert_eq!(
            transfer_size_request(Sequence::default())[4..6],
            [0x00, 0x22]
        );
    }

    #[test]
    fn decodes_the_device_info_reply() {
        let payload = [
            0x08, 0x4D, 0x10, 0x01, 0x18, 0x02, 0x20, 0x03, 0x40, 0x02, 0x4A, 0x06, 0xC0, 0xFF,
            0xEE, 0x01, 0x02, 0x03, 0x5A, 0x07, 0x08, 0x84, 0x20, 0x10, 0x01, 0x18, 0x57,
        ];

        assert_eq!(
            decode_device_info(&payload),
            Ok(DeviceInfo {
                device_id: Some(77),
                firmware: FirmwareVersion {
                    major: 1,
                    minor: 2,
                    micro: 3
                },
                device_type: Some(DeviceType::Ring),
                mac_address: Some(vec![0xC0, 0xFF, 0xEE, 0x01, 0x02, 0x03]),
                battery: Some(Battery {
                    level_percent: Some(87),
                    status: Some(BatteryStatus::Charging)
                })
            })
        );
    }

    #[test]
    fn leaves_absent_device_info_fields_empty() {
        assert_eq!(
            decode_device_info(&[0x08, 0x4D]),
            Ok(DeviceInfo {
                device_id: Some(77),
                firmware: FirmwareVersion {
                    major: 0,
                    minor: 0,
                    micro: 0
                },
                device_type: None,
                mac_address: None,
                battery: None
            })
        );
    }

    #[test]
    fn rejects_a_battery_level_wider_than_a_byte() {
        assert_eq!(
            decode_device_info(&[0x5A, 0x03, 0x18, 0xAC, 0x02]),
            Err(Error::FieldOutOfRange {
                number: 3,
                value: 300
            })
        );
    }

    #[test]
    fn maps_every_documented_device_and_battery_code() {
        let codes = (
            [0, 1, 3].map(DeviceType::from),
            [0, 2, 3, 4].map(BatteryStatus::from),
        );

        assert_eq!(
            codes,
            (
                [DeviceType::Watch, DeviceType::Band, DeviceType::Other(3)],
                [
                    BatteryStatus::Normal,
                    BatteryStatus::Full,
                    BatteryStatus::Low,
                    BatteryStatus::Other(4)
                ]
            )
        );
    }

    #[test]
    fn decodes_the_watch_clock() {
        let mut payload = vec![0x08, 0x01];
        payload.extend_from_slice(&SET_TIME_BODY[2..]);

        assert_eq!(decode_time_reply(&payload), Ok(NOVEMBER_29_2026));
    }

    #[test]
    fn rejects_a_time_reply_without_the_time() {
        assert_eq!(
            decode_time_reply(&[0x08, 0x01]),
            Err(Error::MissingField { number: 2 })
        );
    }

    #[test]
    fn rejects_a_clock_without_its_year() {
        assert_eq!(
            decode_time_reply(&[0x12, 0x02, 0x10, 0x0B]),
            Err(Error::MissingField { number: 1 })
        );
    }

    #[test]
    fn decodes_a_successful_bind_with_its_pairing_code() {
        assert_eq!(
            decode_bind_reply(&[0x08, 0x03, 0x10, 0x02, 0x22, 0x04, 0x31, 0x32, 0x33, 0x34]),
            Ok(BindReply {
                outcome: BindOutcome::Succeeded,
                pairing_code: Some(b"1234".to_vec())
            })
        );
    }

    #[test]
    fn maps_every_documented_bind_flag() {
        let outcomes: Vec<_> = (0..=7).map(BindOutcome::from).collect();

        assert_eq!(
            outcomes,
            vec![
                BindOutcome::Requested,
                BindOutcome::Failed,
                BindOutcome::Succeeded,
                BindOutcome::AlreadyBound,
                BindOutcome::SaveData,
                BindOutcome::Account,
                BindOutcome::NeedsCharging,
                BindOutcome::Other(7)
            ]
        );
    }

    #[test]
    fn decodes_the_transfer_size() {
        assert_eq!(
            decode_transfer_size(&[0x08, 0x01, 0x10, 0xF7, 0x01, 0x18, 0x01]),
            Ok(247)
        );
    }

    #[test]
    fn rejects_malformed_protobuf() {
        assert_eq!(
            decode_transfer_size(&[0x12, 0x05, 0x01]),
            Err(Error::Protobuf(crate::protobuf::Error::Truncated))
        );
    }
}
