use std::fmt;

use crate::jstyle::bcd::{decode_date_time, encode_date_time};
use crate::jstyle::{Error, encode_command, reply_values};
use crate::time::{LocalDateTime, UtcOffset};

pub(super) const SET_TIME: u8 = 0x01;
const SET_USER: u8 = 0x02;
const GET_BATTERY: u8 = 0x13;
const GET_FIRMWARE_VERSION: u8 = 0x27;
const GET_DEVICE_TIME: u8 = 0x41;
const RESERVED: u8 = 0x00;
const EAST_OF_UTC: u16 = 0x8000;
const CLOCK_LENGTH: usize = 6;

/// The first command of a session, sent once FFF7 notifications are on.
pub fn get_device_time_command() -> Vec<u8> {
    encode_command(GET_DEVICE_TIME, &[]).expect("an empty payload always fits a frame")
}

/// The watch's local clock; the file-transfer length and AGPS expiry that follow are not decoded.
pub fn decode_device_time(notification: &[u8]) -> Result<LocalDateTime, Error> {
    decode_date_time(reply_values::<CLOCK_LENGTH>(notification, GET_DEVICE_TIME)?)
}

/// Phone local time, a reserved zero, then |offset| in minutes as u16 LE with bit 15 set east of UTC.
pub fn set_time_command(time: LocalDateTime, offset: UtcOffset) -> Result<Vec<u8>, Error> {
    let mut payload = encode_date_time(time)?.to_vec();
    payload.push(RESERVED);
    payload.extend_from_slice(&encoded_utc_offset(offset)?.to_le_bytes());
    encode_command(SET_TIME, &payload)
}

fn encoded_utc_offset(offset: UtcOffset) -> Result<u16, Error> {
    let minutes = offset.minutes.unsigned_abs();
    if minutes >= EAST_OF_UTC {
        return Err(Error::UtcOffsetOutOfRange {
            minutes: offset.minutes,
        });
    }
    let east = if offset.minutes > 0 { EAST_OF_UTC } else { 0 };
    Ok(minutes | east)
}

pub fn get_battery_command() -> Vec<u8> {
    encode_command(GET_BATTERY, &[]).expect("an empty payload always fits a frame")
}

/// Battery level in percent.
pub fn decode_battery(notification: &[u8]) -> Result<u8, Error> {
    let [percent] = reply_values(notification, GET_BATTERY)?;
    Ok(percent)
}

/// Four version parts, most significant first, shown in hex without padding as the vendor app does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareVersion(pub [u8; 4]);

impl fmt::Display for FirmwareVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [first, second, third, fourth] = self.0;
        write!(formatter, "{first:X}.{second:X}.{third:X}.{fourth:X}")
    }
}

pub fn get_firmware_version_command() -> Vec<u8> {
    encode_command(GET_FIRMWARE_VERSION, &[]).expect("an empty payload always fits a frame")
}

pub fn decode_firmware_version(notification: &[u8]) -> Result<FirmwareVersion, Error> {
    reply_values(notification, GET_FIRMWARE_VERSION).map(FirmwareVersion)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sex {
    Female = 0,
    Male = 1,
}

/// The one profile the watch keeps; the vendor app always sends age 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserProfile {
    pub sex: Sex,
    pub age_years: u8,
    pub height_cm: u8,
    pub weight_kg: u8,
    pub stride_cm: u8,
}

pub fn set_user_command(profile: UserProfile) -> Vec<u8> {
    encode_command(
        SET_USER,
        &[
            profile.sex as u8,
            profile.age_years,
            profile.height_cm,
            profile.weight_kg,
            profile.stride_cm,
        ],
    )
    .expect("five bytes always fit a frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const OFFSET_BYTES: std::ops::Range<usize> = 8..10;
    const NOVEMBER_29_2026_19_30_05: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 19,
        minute: 30,
        second: 5,
    };

    fn offset_bytes(minutes: i16) -> Result<Vec<u8>, Error> {
        set_time_command(NOVEMBER_29_2026_19_30_05, UtcOffset { minutes })
            .map(|frame| frame[OFFSET_BYTES].to_vec())
    }

    fn profile(sex: Sex) -> UserProfile {
        UserProfile {
            sex,
            age_years: 0,
            height_cm: 175,
            weight_kg: 70,
            stride_cm: 72,
        }
    }

    #[test]
    fn builds_the_documented_device_time_request() {
        assert_eq!(
            get_device_time_command(),
            vec![
                0x41, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x41
            ]
        );
    }

    #[test]
    fn decodes_the_watch_clock() {
        assert_eq!(
            decode_device_time(&[
                0x41, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0xC8, 0x26, 0x12, 0x31
            ]),
            Ok(NOVEMBER_29_2026_19_30_05)
        );
    }

    #[test]
    fn sets_the_clock_with_indias_documented_offset_bytes() {
        assert_eq!(
            set_time_command(NOVEMBER_29_2026_19_30_05, INDIA),
            Ok(vec![
                0x01, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0x4A, 0x81, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x7A
            ])
        );
    }

    #[test]
    fn leaves_the_east_bit_clear_west_of_utc() {
        assert_eq!(offset_bytes(-300), Ok(vec![0x2C, 0x01]));
    }

    #[test]
    fn leaves_the_east_bit_clear_at_utc() {
        assert_eq!(offset_bytes(0), Ok(vec![0x00, 0x00]));
    }

    #[test]
    fn rejects_an_offset_that_reaches_the_east_bit() {
        assert_eq!(
            offset_bytes(i16::MIN),
            Err(Error::UtcOffsetOutOfRange { minutes: i16::MIN })
        );
    }

    #[test]
    fn builds_the_documented_battery_request() {
        assert_eq!(
            get_battery_command(),
            vec![
                0x13, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x13
            ]
        );
    }

    #[test]
    fn decodes_the_battery_percentage() {
        assert_eq!(decode_battery(&[0x13, 0x55]), Ok(85));
    }

    #[test]
    fn builds_the_documented_firmware_version_request() {
        assert_eq!(
            get_firmware_version_command(),
            vec![
                0x27, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x27
            ]
        );
    }

    #[test]
    fn shows_the_documented_firmware_version() {
        assert_eq!(
            decode_firmware_version(&[0x27, 0x01, 0x00, 0x09, 0x02])
                .map(|version| version.to_string()),
            Ok("1.0.9.2".to_string())
        );
    }

    #[test]
    fn shows_version_parts_above_nine_in_upper_case_hex() {
        assert_eq!(
            FirmwareVersion([0x0A, 0x1B, 0x00, 0x10]).to_string(),
            "A.1B.0.10"
        );
    }

    #[test]
    fn sends_a_male_profile() {
        assert_eq!(
            set_user_command(profile(Sex::Male)),
            vec![
                0x02, 0x01, 0x00, 0xAF, 0x46, 0x48, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x40
            ]
        );
    }

    #[test]
    fn codes_female_as_zero() {
        assert_eq!(set_user_command(profile(Sex::Female))[1], 0x00);
    }
}
