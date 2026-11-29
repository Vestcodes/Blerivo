use std::ops::RangeInclusive;

use super::Error;
use super::fields::whole_records;
use crate::time::MinuteOfDay;

/// One numbered reply of a day series that the watch splits across several replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayPart<T> {
    pub index: u8,
    pub values: Vec<T>,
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
}
