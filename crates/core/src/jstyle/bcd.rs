use super::Error;
use crate::time::{LocalDate, LocalDateTime};

const DEVICE_YEAR_EPOCH: u16 = 2000;
const TWO_DIGIT_LIMIT: u8 = 100;
const DECIMAL_BASE: u8 = 10;
const NIBBLE_BITS: u8 = 4;
const LOW_NIBBLE: u8 = 0x0F;

/// YY MM DD hh mm ss in BCD, the year counted from 2000.
pub(super) fn encode_date_time(time: LocalDateTime) -> Result<[u8; 6], Error> {
    let [year, month, day] = encode_date(time.date())?;
    Ok([
        year,
        month,
        day,
        to_bcd(time.hour),
        to_bcd(time.minute),
        to_bcd(time.second),
    ])
}

/// YY MM DD in BCD, the year counted from 2000.
pub(super) fn encode_date(date: LocalDate) -> Result<[u8; 3], Error> {
    let year = date
        .year
        .checked_sub(DEVICE_YEAR_EPOCH)
        .and_then(|year| u8::try_from(year).ok())
        .filter(|year| *year < TWO_DIGIT_LIMIT)
        .ok_or(Error::YearOutOfRange { year: date.year })?;
    Ok([to_bcd(year), to_bcd(date.month), to_bcd(date.day)])
}

/// YY MM DD hh mm ss in BCD, the year counted from 2000.
pub(super) fn decode_date_time(bytes: [u8; 6]) -> Result<LocalDateTime, Error> {
    if let Some(byte) = bytes.into_iter().find(|&byte| !is_bcd(byte)) {
        return Err(Error::InvalidBcd { byte });
    }
    let [year, month, day, hour, minute, second] = bytes.map(from_bcd);
    Ok(LocalDateTime {
        year: DEVICE_YEAR_EPOCH + u16::from(year),
        month,
        day,
        hour,
        minute,
        second,
    })
}

fn is_bcd(byte: u8) -> bool {
    byte >> NIBBLE_BITS < DECIMAL_BASE && byte & LOW_NIBBLE < DECIMAL_BASE
}

fn to_bcd(value: u8) -> u8 {
    ((value / DECIMAL_BASE) << NIBBLE_BITS) | (value % DECIMAL_BASE)
}

fn from_bcd(byte: u8) -> u8 {
    (byte >> NIBBLE_BITS) * DECIMAL_BASE + (byte & LOW_NIBBLE)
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

    fn on_year(year: u16) -> LocalDate {
        LocalDate {
            year,
            month: 1,
            day: 1,
        }
    }

    #[test]
    fn encodes_each_part_as_two_bcd_digits() {
        assert_eq!(
            encode_date_time(NOVEMBER_29_2026_19_30_05),
            Ok([0x26, 0x11, 0x29, 0x19, 0x30, 0x05])
        );
    }

    #[test]
    fn encodes_2099_as_the_last_two_digit_year() {
        assert_eq!(encode_date(on_year(2099)), Ok([0x99, 0x01, 0x01]));
    }

    #[test]
    fn rejects_a_year_after_2099() {
        assert_eq!(
            encode_date(on_year(2100)),
            Err(Error::YearOutOfRange { year: 2100 })
        );
    }

    #[test]
    fn rejects_a_year_before_2000() {
        assert_eq!(
            encode_date(on_year(1999)),
            Err(Error::YearOutOfRange { year: 1999 })
        );
    }

    #[test]
    fn decodes_bcd_digits_into_a_date_time() {
        assert_eq!(
            decode_date_time([0x26, 0x11, 0x29, 0x19, 0x30, 0x05]),
            Ok(NOVEMBER_29_2026_19_30_05)
        );
    }

    #[test]
    fn rejects_a_low_nibble_above_nine() {
        assert_eq!(
            decode_date_time([0x26, 0x1A, 0x29, 0x19, 0x30, 0x05]),
            Err(Error::InvalidBcd { byte: 0x1A })
        );
    }

    #[test]
    fn rejects_a_high_nibble_above_nine() {
        assert_eq!(
            decode_date_time([0x26, 0x11, 0x29, 0x19, 0x30, 0xA5]),
            Err(Error::InvalidBcd { byte: 0xA5 })
        );
    }
}
