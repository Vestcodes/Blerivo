use super::{Error, encode_frame};
use crate::time::MinuteOfDay;

pub(super) const FITNESS_CLASS: u8 = 0x01;
pub(super) const OLDEST_DAY_OFFSET: u8 = 6;
pub(super) const LAST_HOUR: u8 = 23;

const SLOT_MINUTES: u16 = 5;
const U16_SLOT_LENGTH: usize = 2;
const NO_U16_DATA: u16 = 0xFFFF;
const NO_U8_DATA: u8 = 0xFF;

/// A day's history request, `day_offset` days back (0 is today, 6 the oldest), for an inclusive hour range.
pub(super) fn day_history_request(
    command: u8,
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    validate_day_range(day_offset, start_hour, end_hour)?;
    encode_frame(FITNESS_CLASS, command, &[day_offset, start_hour, end_hour])
}

pub(super) fn validate_day_range(
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<(), Error> {
    if day_offset > OLDEST_DAY_OFFSET {
        return Err(Error::InvalidDayOffset { day_offset });
    }
    if start_hour > end_hour || end_hour > LAST_HOUR {
        return Err(Error::InvalidHourRange {
            start_hour,
            end_hour,
        });
    }
    Ok(())
}

/// Five-minute slots of little-endian u16 values from `start_hour`; FF FF marks a slot without data.
pub(super) fn u16_slots(payload: &[u8], start_hour: u8) -> Result<Vec<(MinuteOfDay, u16)>, Error> {
    if !payload.len().is_multiple_of(U16_SLOT_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: U16_SLOT_LENGTH,
        });
    }
    let (slots, _) = payload.as_chunks::<U16_SLOT_LENGTH>();
    Ok(slot_minutes(start_hour)
        .zip(slots.iter().map(|slot| u16::from_le_bytes(*slot)))
        .filter(|(_, value)| *value != NO_U16_DATA)
        .collect())
}

/// Five-minute slots of one byte each from `start_hour`; FF marks a slot without data.
pub(super) fn u8_slots(payload: &[u8], start_hour: u8) -> Vec<(MinuteOfDay, u8)> {
    slot_minutes(start_hour)
        .zip(payload.iter().copied())
        .filter(|(_, value)| *value != NO_U8_DATA)
        .collect()
}

fn slot_minutes(start_hour: u8) -> impl Iterator<Item = MinuteOfDay> {
    let first_minute = MinuteOfDay::at(u16::from(start_hour), 0).0;
    (first_minute..)
        .step_by(usize::from(SLOT_MINUTES))
        .map(MinuteOfDay)
}
