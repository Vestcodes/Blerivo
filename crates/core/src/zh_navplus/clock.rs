use std::ops::RangeInclusive;

use super::Error;
use crate::time::{LocalDate, LocalDateTime};

const DEVICE_YEAR_EPOCH: u16 = 2000;
const YEAR_FIELD_LIMIT: u16 = 1 << 6;
const YEAR_SHIFT: u32 = 26;
const MONTH_SHIFT: u32 = 22;
const DAY_SHIFT: u32 = 17;
const HOUR_SHIFT: u32 = 12;
const MINUTE_SHIFT: u32 = 6;
const DATE_YEAR_SHIFT: u16 = 9;
const DATE_MONTH_SHIFT: u16 = 5;
const FOUR_BITS: u32 = 0x0F;
const FIVE_BITS: u32 = 0x1F;
const SIX_BITS: u32 = 0x3F;
const EARLIEST_REPORT_YEAR: u16 = 2017;
const MONTHS: RangeInclusive<u8> = 1..=12;
const NO_DAY: u8 = 0;

/// 32 bits from the top: year - 2000 (6), month (4), day (5), hour (5), minute (6), second (6).
pub(super) fn pack_time(time: LocalDateTime) -> Result<u32, Error> {
    let year = time
        .year
        .checked_sub(DEVICE_YEAR_EPOCH)
        .filter(|year| *year < YEAR_FIELD_LIMIT)
        .ok_or(Error::YearOutOfRange { year: time.year })?;
    Ok(u32::from(year) << YEAR_SHIFT
        | u32::from(time.month) << MONTH_SHIFT
        | u32::from(time.day) << DAY_SHIFT
        | u32::from(time.hour) << HOUR_SHIFT
        | u32::from(time.minute) << MINUTE_SHIFT
        | u32::from(time.second))
}

pub(super) fn unpack_time(packed: u32) -> LocalDateTime {
    LocalDateTime {
        year: DEVICE_YEAR_EPOCH + (packed >> YEAR_SHIFT) as u16,
        month: field(packed >> MONTH_SHIFT, FOUR_BITS),
        day: field(packed >> DAY_SHIFT, FIVE_BITS),
        hour: field(packed >> HOUR_SHIFT, FIVE_BITS),
        minute: field(packed >> MINUTE_SHIFT, SIX_BITS),
        second: field(packed, SIX_BITS),
    }
}

/// 16 bits: unused (1), year - 2000 (6), month (4), day (5); the vendor drops years before 2017 and zero days.
pub(super) fn unpack_date(packed: u16) -> Result<LocalDate, Error> {
    let packed = u32::from(packed);
    let date = LocalDate {
        year: DEVICE_YEAR_EPOCH + u16::from(field(packed >> DATE_YEAR_SHIFT, SIX_BITS)),
        month: field(packed >> DATE_MONTH_SHIFT, FOUR_BITS),
        day: field(packed, FIVE_BITS),
    };
    if date.year >= EARLIEST_REPORT_YEAR && MONTHS.contains(&date.month) && date.day != NO_DAY {
        Ok(date)
    } else {
        Err(Error::InvalidDate {
            year: date.year,
            month: date.month,
            day: date.day,
        })
    }
}

fn field(shifted: u32, mask: u32) -> u8 {
    (shifted & mask) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_year(year: u16) -> LocalDateTime {
        LocalDateTime {
            year,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        }
    }

    fn invalid(year: u16, month: u8, day: u8) -> Result<LocalDate, Error> {
        Err(Error::InvalidDate { year, month, day })
    }

    #[test]
    fn rejects_a_year_before_2000() {
        assert_eq!(
            pack_time(at_year(1999)),
            Err(Error::YearOutOfRange { year: 1999 })
        );
    }

    #[test]
    fn rejects_a_year_past_the_six_bit_field() {
        assert_eq!(
            pack_time(at_year(2064)),
            Err(Error::YearOutOfRange { year: 2064 })
        );
    }

    #[test]
    fn unpacks_every_field_of_a_packed_time() {
        assert_eq!(
            unpack_time(0x6AFA_83DE),
            LocalDateTime {
                year: 2026,
                month: 11,
                day: 29,
                hour: 8,
                minute: 15,
                second: 30,
            }
        );
    }

    #[test]
    fn unpacks_a_date_ignoring_the_unused_top_bit() {
        assert_eq!(
            unpack_date(0xB57C),
            Ok(LocalDate {
                year: 2026,
                month: 11,
                day: 28
            })
        );
    }

    #[test]
    fn keeps_2017_the_first_year_the_vendor_accepts() {
        assert!(unpack_date(0x2221).is_ok());
    }

    #[test]
    fn rejects_a_year_before_2017() {
        assert_eq!(unpack_date(0x2021), invalid(2016, 1, 1));
    }

    #[test]
    fn rejects_a_zero_month() {
        assert_eq!(unpack_date(0x341C), invalid(2026, 0, 28));
    }

    #[test]
    fn rejects_a_month_past_december() {
        assert_eq!(unpack_date(0x35A1), invalid(2026, 13, 1));
    }

    #[test]
    fn rejects_a_zero_day() {
        assert_eq!(unpack_date(0x3560), invalid(2026, 11, 0));
    }
}
