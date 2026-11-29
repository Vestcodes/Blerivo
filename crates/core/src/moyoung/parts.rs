use std::ops::RangeInclusive;

use super::fields::whole_records;
use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Sample, SlotReading, slot_samples};
use crate::time::{LocalDay, MinuteOfDay};

const RING_SLOT_MINUTES: u16 = 1;

/// One numbered reply of a day series that the watch splits across several replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayPart<T> {
    pub index: u8,
    pub values: Vec<T>,
}

/// A 24-hour series of 1-minute slots: minutes before the split are today's, the rest yesterday's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinuteRing<R> {
    pub today: Vec<R>,
    pub yesterday: Vec<R>,
}

impl<R: SlotReading> MinuteRing<R> {
    pub fn samples(
        &self,
        today: LocalDay,
        yesterday: LocalDay,
    ) -> Result<Vec<Sample>, InstantOutOfRange> {
        let mut samples = slot_samples(yesterday, &self.yesterday, RING_SLOT_MINUTES)?;
        samples.extend(slot_samples(today, &self.today, RING_SLOT_MINUTES)?);
        Ok(samples)
    }
}

/// Joins the ring's parts in index order, one minute of the day per slot, and splits them at `now`.
pub(super) fn split_minute_ring<T: Copy, R>(
    parts: &[DayPart<Option<T>>],
    now: MinuteOfDay,
    reading: impl Fn(MinuteOfDay, T) -> R,
) -> MinuteRing<R> {
    let (today, yesterday) = join_day_parts(parts, RING_SLOT_MINUTES)
        .into_iter()
        .filter_map(|(minute, value)| value.map(|value| (minute, value)))
        .partition::<Vec<_>, _>(|(minute, _)| *minute < now);
    let readings = |slots: Vec<(MinuteOfDay, T)>| {
        slots
            .into_iter()
            .map(|(minute, value)| reading(minute, value))
            .collect()
    };
    MinuteRing {
        today: readings(today),
        yesterday: readings(yesterday),
    }
}

/// Asks for part `index` of a day series whose parts run from 0 to `last_index`.
pub(super) fn part_request(command: u8, index: u8, last_index: u8) -> Result<Vec<u8>, Error> {
    if index > last_index {
        return Err(Error::InvalidPartIndex { index });
    }
    encode_frame(command, &[index])
}

/// An index byte, then one `N`-byte value per slot.
pub(super) fn decode_fixed_width_part<const N: usize, T>(
    payload: &[u8],
    value: impl Fn([u8; N]) -> T,
) -> Result<DayPart<T>, Error> {
    let (&index, slots) = payload.split_first().ok_or(Error::EmptyPayload)?;
    let values = whole_records::<N>(slots)?
        .iter()
        .map(|bytes| value(*bytes))
        .collect();
    Ok(DayPart { index, values })
}

/// An index byte, then one byte per slot; a value outside `valid` is a slot without a reading.
pub(super) fn decode_byte_part(
    payload: &[u8],
    valid: RangeInclusive<u8>,
) -> Result<DayPart<Option<u8>>, Error> {
    decode_fixed_width_part(payload, |[value]| valid.contains(&value).then_some(value))
}

/// Joins parts in index order from local midnight, one slot every `slot_minutes`.
pub(super) fn join_day_parts<T: Copy>(
    parts: &[DayPart<T>],
    slot_minutes: u16,
) -> Vec<(MinuteOfDay, T)> {
    let mut ordered: Vec<&DayPart<T>> = parts.iter().collect();
    ordered.sort_by_key(|part| part.index);
    ordered
        .iter()
        .flat_map(|part| part.values.iter().copied())
        .zip(slot_starts(slot_minutes))
        .map(|(value, starts_at)| (starts_at, value))
        .collect()
}

fn slot_starts(slot_minutes: u16) -> impl Iterator<Item = MinuteOfDay> {
    (0..=u16::MAX)
        .step_by(usize::from(slot_minutes))
        .map(MinuteOfDay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_values_in_range_and_marks_the_rest_missing() {
        let part = decode_byte_part(&[0x01, 72, 39, 201, 40, 200], 40..=200);

        assert_eq!(
            part,
            Ok(DayPart {
                index: 1,
                values: vec![Some(72), None, None, Some(40), Some(200)]
            })
        );
    }

    #[test]
    fn rejects_an_empty_payload() {
        assert_eq!(decode_byte_part(&[], 40..=200), Err(Error::EmptyPayload));
    }

    #[test]
    fn reads_wider_values_after_the_index() {
        let part = decode_fixed_width_part(&[0x02, 0x10, 0x27, 0x01, 0x00], u16::from_le_bytes);

        assert_eq!(
            part,
            Ok(DayPart {
                index: 2,
                values: vec![10_000, 1]
            })
        );
    }

    #[test]
    fn rejects_values_that_split_a_slot() {
        assert_eq!(
            decode_fixed_width_part(&[0x02, 0x10, 0x27, 0x01], u16::from_le_bytes),
            Err(Error::InvalidRecordLength {
                length: 3,
                record_length: 2
            })
        );
    }

    #[test]
    fn joins_parts_in_index_order_at_the_slot_length() {
        let parts = [
            DayPart {
                index: 1,
                values: vec![30],
            },
            DayPart {
                index: 0,
                values: vec![10, 20],
            },
        ];

        assert_eq!(
            join_day_parts(&parts, 30),
            vec![
                (MinuteOfDay(0), 10),
                (MinuteOfDay(30), 20),
                (MinuteOfDay(60), 30)
            ]
        );
    }

    #[test]
    fn splits_a_ring_at_the_current_minute() {
        let parts = [
            DayPart {
                index: 1,
                values: vec![Some(3)],
            },
            DayPart {
                index: 0,
                values: vec![Some(1), None],
            },
        ];

        assert_eq!(
            split_minute_ring(&parts, MinuteOfDay(2), |minute, value| (minute, value)),
            MinuteRing {
                today: vec![(MinuteOfDay(0), 1)],
                yesterday: vec![(MinuteOfDay(2), 3)]
            }
        );
    }
}
