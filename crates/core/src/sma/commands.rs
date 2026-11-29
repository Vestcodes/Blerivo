use super::{Error, KeyFlag, request_frame};
use crate::time::{LocalDateTime, UtcOffset};

const SETTING_COMMAND: u8 = 0x02;
const CONNECT_COMMAND: u8 = 0x03;
const TIME_KEY: u8 = 0x01;
const TIME_ZONE_KEY: u8 = 0x02;
const BATTERY_KEY: u8 = 0x03;
const IDENTITY_KEY: u8 = 0x01;
const SESSION_KEY: u8 = 0x02;
const DEVICE_YEAR_EPOCH: u16 = 2000;
const MINUTES_PER_QUARTER_HOUR: i16 = 15;
const ACCEPTED: u8 = 0x00;

/// Binds a watch the first time: the watch remembers `device_id` and answers with its device info.
pub fn identity_create_request(device_id: u32) -> Result<Vec<u8>, Error> {
    connect_request(IDENTITY_KEY, device_id)
}

/// Logs in on every later connect with the id the watch was bound with.
pub fn session_create_request(device_id: u32) -> Result<Vec<u8>, Error> {
    connect_request(SESSION_KEY, device_id)
}

fn connect_request(key: u8, device_id: u32) -> Result<Vec<u8>, Error> {
    let id = i32::try_from(device_id).map_err(|_| Error::DeviceIdOutOfRange { device_id })?;
    request_frame(CONNECT_COMMAND, key, KeyFlag::Create, &id.to_be_bytes())
}

/// Bind and login replies: status 00 means accepted.
pub fn decode_status(payload: &[u8]) -> Result<(), Error> {
    match payload.first() {
        Some(&ACCEPTED) => Ok(()),
        Some(&status) => Err(Error::Rejected { status }),
        None => Err(Error::EmptyPayload),
    }
}

pub fn set_time_zone_request(offset: UtcOffset) -> Result<Vec<u8>, Error> {
    let quarter_hours = i8::try_from(offset.minutes / MINUTES_PER_QUARTER_HOUR).map_err(|_| {
        Error::UtcOffsetOutOfRange {
            minutes: offset.minutes,
        }
    })?;
    request_frame(
        SETTING_COMMAND,
        TIME_ZONE_KEY,
        KeyFlag::Update,
        &quarter_hours.to_be_bytes(),
    )
}

/// Local date and time, with the year counted from 2000.
pub fn set_time_request(time: LocalDateTime) -> Result<Vec<u8>, Error> {
    let year = time
        .year
        .checked_sub(DEVICE_YEAR_EPOCH)
        .and_then(|year| u8::try_from(year).ok())
        .ok_or(Error::YearOutOfRange { year: time.year })?;
    request_frame(
        SETTING_COMMAND,
        TIME_KEY,
        KeyFlag::Update,
        &[
            year,
            time.month,
            time.day,
            time.hour,
            time.minute,
            time.second,
        ],
    )
}

pub fn battery_request() -> Vec<u8> {
    request_frame(SETTING_COMMAND, BATTERY_KEY, KeyFlag::Read, &[])
        .expect("an empty payload always fits a frame")
}

/// The level is a signed byte; the vendor app reports a negative level as zero.
pub fn decode_battery(payload: &[u8]) -> Result<u8, Error> {
    let &level = payload.first().ok_or(Error::EmptyPayload)?;
    Ok(u8::try_from(i8::from_be_bytes([level])).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_documented_bind_request_for_id_1() {
        assert_eq!(
            identity_create_request(1),
            Ok(vec![
                0xAB, 0x01, 0x00, 0x07, 0xD6, 0x72, 0x03, 0x01, 0x20, 0x00, 0x00, 0x00, 0x01
            ])
        );
    }

    #[test]
    fn builds_the_documented_login_request_for_id_1() {
        assert_eq!(
            session_create_request(1),
            Ok(vec![
                0xAB, 0x01, 0x00, 0x07, 0xE5, 0x72, 0x03, 0x02, 0x20, 0x00, 0x00, 0x00, 0x01
            ])
        );
    }

    #[test]
    fn rejects_a_device_id_beyond_a_signed_32_bit_value() {
        assert_eq!(
            identity_create_request(u32::MAX),
            Err(Error::DeviceIdOutOfRange {
                device_id: u32::MAX
            })
        );
    }

    #[test]
    fn reads_an_accepted_status() {
        assert_eq!(decode_status(&[0x00]), Ok(()));
    }

    #[test]
    fn surfaces_a_rejected_status() {
        assert_eq!(decode_status(&[0x02]), Err(Error::Rejected { status: 2 }));
    }

    #[test]
    fn rejects_an_empty_status() {
        assert_eq!(decode_status(&[]), Err(Error::EmptyPayload));
    }

    #[test]
    fn builds_the_documented_india_time_zone_request() {
        assert_eq!(
            set_time_zone_request(UtcOffset { minutes: 330 }),
            Ok(vec![
                0xAB, 0x01, 0x00, 0x04, 0xB6, 0x21, 0x02, 0x02, 0x00, 0x16
            ])
        );
    }

    #[test]
    fn rejects_an_offset_beyond_a_signed_byte_of_quarter_hours() {
        assert_eq!(
            set_time_zone_request(UtcOffset { minutes: 2_000 }),
            Err(Error::UtcOffsetOutOfRange { minutes: 2_000 })
        );
    }

    #[test]
    fn builds_the_documented_set_time_request() {
        let evening = LocalDateTime {
            year: 2026,
            month: 11,
            day: 28,
            hour: 19,
            minute: 0,
            second: 0,
        };

        assert_eq!(
            set_time_request(evening),
            Ok(vec![
                0xAB, 0x01, 0x00, 0x09, 0x02, 0x89, 0x02, 0x01, 0x00, 0x1A, 0x0B, 0x1C, 0x13, 0x00,
                0x00
            ])
        );
    }

    #[test]
    fn rejects_a_year_before_2000() {
        let past = LocalDateTime {
            year: 1999,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        };

        assert_eq!(
            set_time_request(past),
            Err(Error::YearOutOfRange { year: 1999 })
        );
    }

    #[test]
    fn builds_the_documented_battery_read() {
        assert_eq!(
            battery_request(),
            vec![0xAB, 0x01, 0x00, 0x03, 0xFC, 0xA0, 0x02, 0x03, 0x10]
        );
    }

    #[test]
    fn reads_a_negative_battery_level_as_zero() {
        assert_eq!(decode_battery(&[0xFF]), Ok(0));
    }

    #[test]
    fn reads_the_battery_percentage() {
        assert_eq!(decode_battery(&[0x55]), Ok(85));
    }
}
