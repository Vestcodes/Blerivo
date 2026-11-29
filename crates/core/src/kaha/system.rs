use super::{Error, Frame, encode_frame};
use crate::time::{LocalDateTime, UtcOffset};

const SYSTEM_CLASS: u8 = 0x00;
const GET_DEVICE_TIME: u8 = 0x06;
const SET_DEVICE_TIME: u8 = 0x87;
const SET_PHONE_TYPE: u8 = 0x86;
const ANDROID_PHONE_TYPE: u8 = 0x00;
const POSITIVE_OFFSET: u8 = b'+';
const NEGATIVE_OFFSET: u8 = b'-';
const YEARS_PER_CENTURY: u16 = 100;
const DEVICE_TIME_LENGTH: usize = 7;
const ACCEPTED: u8 = 1;
const ACK_LENGTH: usize = 1;

/// The first frame of every session: the reply tells whether the watch clock drifted or reset.
pub fn get_device_time_command() -> Vec<u8> {
    encode_frame(SYSTEM_CLASS, GET_DEVICE_TIME, &[]).expect("an empty payload always fits a frame")
}

pub fn set_device_time_command(time: LocalDateTime, offset: UtcOffset) -> Result<Vec<u8>, Error> {
    let century = u8::try_from(time.year / YEARS_PER_CENTURY)
        .map_err(|_| Error::YearOutOfRange { year: time.year })?;
    let year_of_century = (time.year % YEARS_PER_CENTURY) as u8;
    let sign = if offset.is_negative() {
        NEGATIVE_OFFSET
    } else {
        POSITIVE_OFFSET
    };
    let payload = [
        century,
        year_of_century,
        time.month,
        time.day,
        time.hour,
        time.minute,
        time.second,
        sign,
        offset.whole_hours() as u8,
        offset.remaining_minutes() as u8,
    ];
    encode_frame(SYSTEM_CLASS, SET_DEVICE_TIME, &payload)
}

/// Sent after the clock; the watch only reports itself connected once it is acknowledged.
pub fn set_phone_type_command() -> Vec<u8> {
    encode_frame(SYSTEM_CLASS, SET_PHONE_TYPE, &[ANDROID_PHONE_TYPE])
        .expect("a one-byte payload always fits a frame")
}

pub fn decode_device_time(payload: &[u8]) -> Result<LocalDateTime, Error> {
    let [century, year, month, day, hour, minute, second, ..] = payload else {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum: DEVICE_TIME_LENGTH,
        });
    };
    Ok(LocalDateTime {
        year: u16::from(*century) * YEARS_PER_CENTURY + u16::from(*year),
        month: *month,
        day: *day,
        hour: *hour,
        minute: *minute,
        second: *second,
    })
}

pub(super) fn is_device_time(frame: &Frame) -> bool {
    frame.answers(&[SYSTEM_CLASS, GET_DEVICE_TIME])
}

pub(super) fn is_clock_ack(frame: &Frame) -> bool {
    frame.answers(&[SYSTEM_CLASS, SET_DEVICE_TIME])
}

pub(super) fn is_phone_type_ack(frame: &Frame) -> bool {
    frame.answers(&[SYSTEM_CLASS, SET_PHONE_TYPE])
}

/// An ack's first byte is 1 when the watch accepts the command; 0 means it is busy.
pub(super) fn check_ack(ack: &Frame) -> Result<(), Error> {
    match ack.payload.first() {
        Some(&ACCEPTED) => Ok(()),
        Some(&status) => Err(Error::CommandRefused {
            command: ack.command,
            status,
        }),
        None => Err(Error::PayloadTooShort {
            length: 0,
            minimum: ACK_LENGTH,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_10_05_30: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 5,
        second: 30,
    };

    #[test]
    fn reads_the_device_time_with_class_00_command_06() {
        assert_eq!(get_device_time_command(), vec![0x00, 0x06, 0x04, 0x00]);
    }

    #[test]
    fn sets_the_local_time_and_a_positive_offset() {
        let command =
            set_device_time_command(NOVEMBER_29_2026_10_05_30, UtcOffset { minutes: 330 });

        assert_eq!(
            command,
            Ok(vec![
                0x00, 0x87, 0x0E, 0x00, 20, 26, 11, 29, 10, 5, 30, b'+', 5, 30
            ])
        );
    }

    #[test]
    fn writes_a_negative_offset_as_a_minus_sign_and_its_magnitude() {
        let command =
            set_device_time_command(NOVEMBER_29_2026_10_05_30, UtcOffset { minutes: -210 });

        assert_eq!(
            command.map(|bytes| bytes[11..].to_vec()),
            Ok(vec![b'-', 3, 30])
        );
    }

    #[test]
    fn rejects_a_year_beyond_the_century_byte() {
        let far_future = LocalDateTime {
            year: 26_000,
            ..NOVEMBER_29_2026_10_05_30
        };

        assert_eq!(
            set_device_time_command(far_future, UtcOffset { minutes: 0 }),
            Err(Error::YearOutOfRange { year: 26_000 })
        );
    }

    #[test]
    fn announces_an_android_phone() {
        assert_eq!(set_phone_type_command(), vec![0x00, 0x86, 0x05, 0x00, 0x00]);
    }

    #[test]
    fn decodes_the_watch_clock() {
        assert_eq!(
            decode_device_time(&[20, 26, 11, 29, 10, 5, 30]),
            Ok(NOVEMBER_29_2026_10_05_30)
        );
    }

    #[test]
    fn rejects_an_ack_without_a_status_byte() {
        let empty_clock_ack = Frame {
            class: 0x80,
            command: SET_DEVICE_TIME,
            payload: vec![],
        };

        assert_eq!(
            check_ack(&empty_clock_ack),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    #[test]
    fn rejects_a_clock_reply_shorter_than_seven_bytes() {
        assert_eq!(
            decode_device_time(&[20, 26, 11]),
            Err(Error::PayloadTooShort {
                length: 3,
                minimum: 7
            })
        );
    }
}
