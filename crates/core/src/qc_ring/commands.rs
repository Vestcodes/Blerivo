use super::bcd::to_bcd;
use super::{Error, Payload, encode_command_frame};
use crate::time::LocalDateTime;

const BIND_SUCCESS: u8 = 0x10;
const SET_TIME: u8 = 0x01;
const GET_BATTERY: u8 = 0x03;
const ENGLISH: u8 = 0x01;
const YEAR_EPOCH: u16 = 2000;
const YEARS_PER_CENTURY: u16 = 100;
const CHARGING: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

/// Sent once after every connect, once both notifications are on; the ring sends no reply.
pub fn bind_command() -> Vec<u8> {
    encode_command_frame(BIND_SUCCESS, &[]).expect("an empty payload always fits a frame")
}

/// Local wall-clock time in BCD from 2000, then the language byte, fixed to the app's default English.
pub fn set_time_command(time: LocalDateTime) -> Result<Vec<u8>, Error> {
    let year_of_century = time
        .year
        .checked_sub(YEAR_EPOCH)
        .filter(|year| *year < YEARS_PER_CENTURY)
        .ok_or(Error::YearOutOfRange { year: time.year })?;
    let payload = [
        to_bcd(year_of_century as u8)?,
        to_bcd(time.month)?,
        to_bcd(time.day)?,
        to_bcd(time.hour)?,
        to_bcd(time.minute)?,
        to_bcd(time.second)?,
        ENGLISH,
    ];
    encode_command_frame(SET_TIME, &payload)
}

pub fn battery_request() -> Vec<u8> {
    encode_command_frame(GET_BATTERY, &[]).expect("an empty payload always fits a frame")
}

pub fn decode_battery(payload: &Payload) -> Battery {
    let [percent, charging, ..] = *payload;
    Battery {
        percent,
        charging: charging == CHARGING,
    }
}

/// The Firmware Revision String (2A26) as the ring sends it; the vendor app upper-cases it.
pub fn decode_firmware_revision(value: &[u8]) -> String {
    String::from_utf8_lossy(value).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::frame::padded_payload;

    const OCTOBER_31_2026_12_34_56: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 10,
        day: 31,
        hour: 12,
        minute: 34,
        second: 56,
    };

    #[test]
    fn builds_the_documented_bind_command() {
        assert_eq!(
            bind_command(),
            vec![0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10]
        );
    }

    #[test]
    fn builds_the_documented_set_time_command() {
        assert_eq!(
            set_time_command(OCTOBER_31_2026_12_34_56),
            Ok(vec![
                0x01, 0x26, 0x10, 0x31, 0x12, 0x34, 0x56, 0x01, 0, 0, 0, 0, 0, 0, 0, 0x05
            ])
        );
    }

    #[test]
    fn rejects_a_year_before_2000() {
        let past = LocalDateTime {
            year: 1999,
            ..OCTOBER_31_2026_12_34_56
        };

        assert_eq!(
            set_time_command(past),
            Err(Error::YearOutOfRange { year: 1999 })
        );
    }

    #[test]
    fn rejects_a_year_after_2099() {
        let future = LocalDateTime {
            year: 2100,
            ..OCTOBER_31_2026_12_34_56
        };

        assert_eq!(
            set_time_command(future),
            Err(Error::YearOutOfRange { year: 2100 })
        );
    }

    #[test]
    fn builds_the_documented_battery_request() {
        assert_eq!(
            battery_request(),
            vec![0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x03]
        );
    }

    #[test]
    fn decodes_the_level_and_charging_flag() {
        assert_eq!(
            decode_battery(&padded_payload(&[85, 1])),
            Battery {
                percent: 85,
                charging: true
            }
        );
    }

    #[test]
    fn keeps_the_firmware_string_as_the_ring_sends_it() {
        assert_eq!(decode_firmware_revision(b"qring_1.00.05"), "qring_1.00.05");
    }
}
