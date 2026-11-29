use crate::readings::{InstantOutOfRange, Measurement, Sample, SlotReading, slot_samples};
use crate::time::{LocalDateTime, LocalDay, MinuteOfDay, UtcOffset};

const MINUTES_PER_READING: u16 = 1;

/// The minute of `starts_at` and every minute after it; minutes past midnight run into the next day.
pub(super) fn minutes_from(starts_at: LocalDateTime) -> impl Iterator<Item = MinuteOfDay> {
    (starts_at.minute_of_day().0..).map(MinuteOfDay)
}

/// One-minute readings on the local day of `starts_at`.
pub(super) fn minute_samples<R: SlotReading>(
    starts_at: LocalDateTime,
    offset: UtcOffset,
    readings: &[R],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let day = LocalDay {
        date: starts_at.date(),
        offset,
    };
    slot_samples(day, readings, MINUTES_PER_READING)
}

pub(super) fn instant_sample(
    at: LocalDateTime,
    offset: UtcOffset,
    measurement: Measurement,
) -> Result<Sample, InstantOutOfRange> {
    let instant = at.instant(offset).ok_or(InstantOutOfRange)?;
    Ok(Sample {
        start: instant,
        end: instant,
        measurement,
    })
}
