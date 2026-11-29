use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDateTime, LocalDay, UnixSeconds, UtcOffset};

const SECONDS_PER_MINUTE: u32 = 60;

/// The slots of an all-day record: slot i starts i slot lengths after local midnight of the record date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DaySlots {
    day: LocalDay,
    slot_seconds: u32,
}

impl DaySlots {
    pub(crate) fn of_minutes(recorded_at: LocalDateTime, offset: UtcOffset, minutes: u32) -> Self {
        Self::of_seconds(
            recorded_at,
            offset,
            minutes.saturating_mul(SECONDS_PER_MINUTE),
        )
    }

    pub(crate) fn of_seconds(recorded_at: LocalDateTime, offset: UtcOffset, seconds: u32) -> Self {
        DaySlots {
            day: LocalDay {
                date: recorded_at.date(),
                offset,
            },
            slot_seconds: seconds,
        }
    }

    /// One sample per slot that holds a reading, in slot order.
    pub(crate) fn samples(
        &self,
        readings: impl IntoIterator<Item = Option<Measurement>>,
    ) -> Result<Vec<Sample>, InstantOutOfRange> {
        (0..)
            .zip(readings)
            .filter_map(|(slot, reading)| reading.map(|measurement| (slot, measurement)))
            .map(|(slot, measurement)| self.sample(slot, measurement))
            .collect()
    }

    fn sample(&self, slot: u32, measurement: Measurement) -> Result<Sample, InstantOutOfRange> {
        let midnight = self.day.instant(0).ok_or(InstantOutOfRange)?;
        let start = slot
            .checked_mul(self.slot_seconds)
            .and_then(|elapsed| midnight.0.checked_add(elapsed))
            .ok_or(InstantOutOfRange)?;
        let end = start
            .checked_add(self.slot_seconds)
            .ok_or(InstantOutOfRange)?;
        Ok(Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026_AT_9: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 9,
        minute: 15,
        second: 30,
    };
    const BPM_72: Option<Measurement> = Some(Measurement::HeartRate { bpm: 72 });

    #[test]
    fn places_slot_i_i_slot_lengths_after_local_midnight_of_the_record_date() {
        let slots = DaySlots::of_minutes(NOVEMBER_29_2026_AT_9, INDIA, 5);

        assert_eq!(
            slots.samples([None, None, BPM_72]),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_891_200),
                end: UnixSeconds(1_795_891_500),
                measurement: Measurement::HeartRate { bpm: 72 },
            }])
        );
    }

    #[test]
    fn counts_a_slot_length_in_seconds() {
        let slots = DaySlots::of_seconds(NOVEMBER_29_2026_AT_9, INDIA, 30);

        assert_eq!(
            slots
                .samples([None, BPM_72])
                .map(|samples| samples[0].start),
            Ok(UnixSeconds(1_795_890_630))
        );
    }

    #[test]
    fn rejects_a_slot_that_ends_after_2106() {
        let slots = DaySlots::of_minutes(NOVEMBER_29_2026_AT_9, INDIA, u32::MAX);

        assert_eq!(slots.samples([BPM_72]), Err(InstantOutOfRange));
    }
}
