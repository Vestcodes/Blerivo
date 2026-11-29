use super::{Error, encode_frame};

pub(super) const FITNESS_CLASS: u8 = 0x01;
pub(super) const OLDEST_DAY_OFFSET: u8 = 6;
pub(super) const LAST_HOUR: u8 = 23;

/// A day's history request, `day_offset` days back (0 is today, 6 the oldest), for an inclusive hour range.
pub(super) fn day_history_request(
    command: u8,
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    if day_offset > OLDEST_DAY_OFFSET {
        return Err(Error::InvalidDayOffset { day_offset });
    }
    if start_hour > end_hour || end_hour > LAST_HOUR {
        return Err(Error::InvalidHourRange {
            start_hour,
            end_hour,
        });
    }
    encode_frame(FITNESS_CLASS, command, &[day_offset, start_hour, end_hour])
}
