use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDay, UnixSeconds};

/// Seconds in one unit of a day record's start time and item offsets.
#[derive(Debug, Clone, Copy)]
pub(super) struct TimeUnit(u32);

impl TimeUnit {
    pub(super) const SECONDS: TimeUnit = TimeUnit(1);
    pub(super) const MINUTES: TimeUnit = TimeUnit(60);
}

/// Places the items of a day record: the first lies its offset after the start time, each next its offset after
/// the one before.
pub(super) struct ItemClock {
    midnight: UnixSeconds,
    unit: TimeUnit,
    units_since_midnight: u64,
}

impl ItemClock {
    pub(super) fn starting(
        day: LocalDay,
        start: u32,
        unit: TimeUnit,
    ) -> Result<Self, InstantOutOfRange> {
        Ok(ItemClock {
            midnight: day.instant(0).ok_or(InstantOutOfRange)?,
            unit,
            units_since_midnight: u64::from(start),
        })
    }

    pub(super) fn next(
        &mut self,
        offset_from_previous: u8,
    ) -> Result<UnixSeconds, InstantOutOfRange> {
        self.next_after(u32::from(offset_from_previous))
    }

    pub(super) fn next_after(
        &mut self,
        offset_from_previous: u32,
    ) -> Result<UnixSeconds, InstantOutOfRange> {
        self.units_since_midnight += u64::from(offset_from_previous);
        let seconds =
            u64::from(self.midnight.0) + self.units_since_midnight * u64::from(self.unit.0);
        u32::try_from(seconds)
            .map(UnixSeconds)
            .map_err(|_| InstantOutOfRange)
    }
}

/// A reading taken at one instant, as a zero-length sample.
pub(super) fn reading_at(at: UnixSeconds, measurement: Measurement) -> Sample {
    Sample {
        start: at,
        end: at,
        measurement,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, UtcOffset};

    const NOVEMBER_29_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        offset: UtcOffset { minutes: 330 },
    };

    #[test]
    fn rejects_an_item_past_2106() {
        let mut clock = ItemClock::starting(NOVEMBER_29_2026_IN_INDIA, u32::MAX, TimeUnit::MINUTES)
            .expect("midnight is in range");

        assert_eq!(clock.next(0), Err(InstantOutOfRange));
    }

    #[test]
    fn rejects_a_day_before_1970() {
        let day = LocalDay {
            date: LocalDate {
                year: 1969,
                month: 12,
                day: 31,
            },
            ..NOVEMBER_29_2026_IN_INDIA
        };

        assert!(ItemClock::starting(day, 0, TimeUnit::SECONDS).is_err());
    }
}
