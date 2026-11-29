use super::Error;
use crate::time::LocalDateTime;

const DEVICE_YEAR_EPOCH: u16 = 2000;
const YEAR_FIELD_LIMIT: u16 = 1 << 6;
const YEAR_SHIFT: u32 = 26;
const MONTH_SHIFT: u32 = 22;
const DAY_SHIFT: u32 = 17;
const HOUR_SHIFT: u32 = 12;
const MINUTE_SHIFT: u32 = 6;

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
}
