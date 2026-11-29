use super::{Error, encode_packet};
use crate::time::LocalDateTime;

const SETTINGS_COMMAND: u8 = 0x02;
const SET_TIME_KEY: u8 = 0x01;
const YEAR_EPOCH: u16 = 2000;
const YEAR: BitField = BitField::new("year", 6, 26);
const MONTH: BitField = BitField::new("month", 4, 22);
const DAY: BitField = BitField::new("day", 5, 17);
const HOUR: BitField = BitField::new("hour", 5, 12);
const MINUTE: BitField = BitField::new("minute", 6, 6);
const SECOND: BitField = BitField::new("second", 6, 0);

/// A named run of `width` bits that starts `shift` bits up a word.
pub(super) struct BitField {
    name: &'static str,
    width: u32,
    shift: u32,
}

impl BitField {
    pub(super) const fn new(name: &'static str, width: u32, shift: u32) -> Self {
        BitField { name, width, shift }
    }

    pub(super) fn pack(&self, value: u32) -> Result<u32, Error> {
        if value >> self.width != 0 {
            return Err(Error::ValueOutOfRange {
                field: self.name,
                value,
            });
        }
        Ok(value << self.shift)
    }
}

/// Sets the watch to local wall time; the watch keeps no time zone, so resend it when the zone changes.
pub fn set_time_request(time: LocalDateTime) -> Result<Vec<u8>, Error> {
    encode_packet(
        SETTINGS_COMMAND,
        SET_TIME_KEY,
        &pack_time(time)?.to_be_bytes(),
    )
}

/// Bits 31-26 year - 2000, 25-22 month, 21-17 day, 16-12 hour, 11-6 minute, 5-0 second.
pub(super) fn pack_time(time: LocalDateTime) -> Result<u32, Error> {
    let year = u32::from(time.year)
        .checked_sub(u32::from(YEAR_EPOCH))
        .ok_or(Error::ValueOutOfRange {
            field: YEAR.name,
            value: u32::from(time.year),
        })?;
    Ok(YEAR.pack(year)?
        | MONTH.pack(u32::from(time.month))?
        | DAY.pack(u32::from(time.day))?
        | HOUR.pack(u32::from(time.hour))?
        | MINUTE.pack(u32::from(time.minute))?
        | SECOND.pack(u32::from(time.second))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAST_PACKABLE_SECOND: LocalDateTime = LocalDateTime {
        year: 2063,
        month: 12,
        day: 31,
        hour: 23,
        minute: 59,
        second: 59,
    };

    #[test]
    fn sets_the_documented_packed_local_time() {
        let morning = LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 8,
            minute: 30,
            second: 15,
        };

        assert_eq!(
            set_time_request(morning),
            Ok(vec![0x02, 0x00, 0x01, 0x00, 0x04, 0x6A, 0xFA, 0x87, 0x8F])
        );
    }

    #[test]
    fn packs_the_last_second_of_2063() {
        assert_eq!(pack_time(LAST_PACKABLE_SECOND), Ok(0xFF3F_7EFB));
    }

    #[test]
    fn rejects_a_year_before_2000() {
        let past = LocalDateTime {
            year: 1999,
            ..LAST_PACKABLE_SECOND
        };

        assert_eq!(
            pack_time(past),
            Err(Error::ValueOutOfRange {
                field: "year",
                value: 1999
            })
        );
    }

    #[test]
    fn rejects_a_year_after_2063() {
        let future = LocalDateTime {
            year: 2064,
            ..LAST_PACKABLE_SECOND
        };

        assert_eq!(
            pack_time(future),
            Err(Error::ValueOutOfRange {
                field: "year",
                value: 64
            })
        );
    }

    #[test]
    fn rejects_a_field_that_would_spill_into_its_neighbour() {
        let invalid = LocalDateTime {
            month: 16,
            ..LAST_PACKABLE_SECOND
        };

        assert_eq!(
            pack_time(invalid),
            Err(Error::ValueOutOfRange {
                field: "month",
                value: 16
            })
        );
    }
}
