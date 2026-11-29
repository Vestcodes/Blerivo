use super::records::{ActivityItem, OffsetValue};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDay, UnixSeconds};

const OFFSETS_WITHOUT_SAMPLE: [u8; 2] = [0, 255];
const CARRIED_OFFSET: u32 = 255;
const ACTIVITY_ITEM_MINUTES: u32 = 15;
const SECONDS_PER_MINUTE: u32 = 60;

/// How far one day's items have run from 00:00 local on the head's date, in the unit of the history's items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DayRun {
    pub(super) day: LocalDay,
    reached: u32,
    carried: u32,
}

impl DayRun {
    pub(super) fn from_midnight(day: LocalDay) -> Self {
        DayRun {
            day,
            reached: 0,
            carried: 0,
        }
    }

    /// Each offset is the gap since the previous item; offsets 0 and 255 hold no sample and carry 255 onward.
    fn place(&mut self, offset: u8) -> Option<u32> {
        if OFFSETS_WITHOUT_SAMPLE.contains(&offset) {
            self.carried = self.carried.saturating_add(CARRIED_OFFSET);
            return None;
        }
        self.reached = self
            .reached
            .saturating_add(self.carried)
            .saturating_add(u32::from(offset));
        self.carried = 0;
        Some(self.reached)
    }

    fn next_item(&mut self) -> u32 {
        let item = self.reached;
        self.reached = self.reached.saturating_add(1);
        item
    }
}

/// Heart-rate offsets count seconds.
pub(super) fn heart_rate_samples(
    run: &mut DayRun,
    items: &[OffsetValue],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    offset_samples(run, items, at_second, |bpm| Measurement::HeartRate { bpm })
}

/// Stress offsets count minutes; the score's scale is the vendor's.
pub(super) fn stress_samples(
    run: &mut DayRun,
    items: &[OffsetValue],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    offset_samples(
        run,
        items,
        |day, minutes| day.instant(minutes),
        |score| Measurement::Stress { score },
    )
}

fn offset_samples(
    run: &mut DayRun,
    items: &[OffsetValue],
    instant: impl Fn(LocalDay, u32) -> Option<UnixSeconds>,
    measurement: impl Fn(u8) -> Measurement,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut samples = Vec::new();
    for item in items {
        let Some(reached) = run.place(item.offset) else {
            continue;
        };
        let at = instant(run.day, reached).ok_or(InstantOutOfRange)?;
        samples.push(Sample {
            start: at,
            end: at,
            measurement: measurement(item.value),
        });
    }
    Ok(samples)
}

fn at_second(day: LocalDay, seconds: u32) -> Option<UnixSeconds> {
    let midnight = day.instant(0)?;
    midnight.0.checked_add(seconds).map(UnixSeconds)
}

/// Item n covers the 15 minutes from 00:00 + 15n, as NoiseFit places them; the head's interval field is ignored.
pub(super) fn activity_samples(
    run: &mut DayRun,
    items: &[ActivityItem],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    items
        .iter()
        .map(|item| {
            let start_minute = run.next_item().saturating_mul(ACTIVITY_ITEM_MINUTES);
            let start = run.day.instant(start_minute).ok_or(InstantOutOfRange)?;
            let end = start
                .0
                .checked_add(ACTIVITY_ITEM_MINUTES * SECONDS_PER_MINUTE)
                .ok_or(InstantOutOfRange)?;
            Ok(Sample {
                start,
                end: UnixSeconds(end),
                measurement: Measurement::StepCount(u32::from(item.steps)),
            })
        })
        .collect()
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

    fn items(pairs: &[(u8, u8)]) -> Vec<OffsetValue> {
        pairs
            .iter()
            .map(|&(offset, value)| OffsetValue { offset, value })
            .collect()
    }

    fn steps(counts: &[u16]) -> Vec<ActivityItem> {
        counts
            .iter()
            .map(|&steps| ActivityItem {
                steps,
                exercise_minutes: 0,
                activity_calories: 0,
                rest_calories: 0,
                distance: 0,
                stand_time: 0,
                wear_time: 0,
            })
            .collect()
    }

    fn at(seconds: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(seconds),
            end: UnixSeconds(seconds),
            measurement,
        }
    }

    fn run() -> DayRun {
        DayRun::from_midnight(NOVEMBER_29_2026_IN_INDIA)
    }

    #[test]
    fn sums_heart_rate_gaps_in_seconds_from_local_midnight() {
        assert_eq!(
            heart_rate_samples(&mut run(), &items(&[(30, 70), (60, 72)])),
            Ok(vec![
                at(1_795_890_630, Measurement::HeartRate { bpm: 70 }),
                at(1_795_890_690, Measurement::HeartRate { bpm: 72 }),
            ])
        );
    }

    #[test]
    fn carries_255_from_an_item_with_offset_255() {
        assert_eq!(
            heart_rate_samples(&mut run(), &items(&[(255, 0), (45, 80)])),
            Ok(vec![at(1_795_890_900, Measurement::HeartRate { bpm: 80 })])
        );
    }

    #[test]
    fn carries_255_from_an_item_with_offset_0() {
        assert_eq!(
            heart_rate_samples(&mut run(), &items(&[(0, 0), (45, 80)])),
            Ok(vec![at(1_795_890_900, Measurement::HeartRate { bpm: 80 })])
        );
    }

    #[test]
    fn continues_a_day_s_run_into_its_next_items_record() {
        let mut run = run();
        let _ = heart_rate_samples(&mut run, &items(&[(30, 70)]));

        assert_eq!(
            heart_rate_samples(&mut run, &items(&[(60, 72)])),
            Ok(vec![at(1_795_890_690, Measurement::HeartRate { bpm: 72 })])
        );
    }

    #[test]
    fn sums_stress_gaps_in_minutes_from_local_midnight() {
        assert_eq!(
            stress_samples(&mut run(), &items(&[(30, 40), (15, 55)])),
            Ok(vec![
                at(1_795_892_400, Measurement::Stress { score: 40 }),
                at(1_795_893_300, Measurement::Stress { score: 55 }),
            ])
        );
    }

    #[test]
    fn places_activity_items_in_15_minute_slots_from_local_midnight() {
        let slot = |start: u32, count| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + 900),
            measurement: Measurement::StepCount(count),
        };

        assert_eq!(
            activity_samples(&mut run(), &steps(&[100, 0, 250])),
            Ok(vec![
                slot(1_795_890_600, 100),
                slot(1_795_891_500, 0),
                slot(1_795_892_400, 250),
            ])
        );
    }

    #[test]
    fn numbers_activity_items_on_across_records() {
        let mut run = run();
        let _ = activity_samples(&mut run, &steps(&[100, 0, 250]));

        assert_eq!(
            activity_samples(&mut run, &steps(&[40])).map(|samples| samples[0].start),
            Ok(UnixSeconds(1_795_893_300))
        );
    }

    #[test]
    fn rejects_a_day_before_1970() {
        let day = LocalDay {
            date: LocalDate {
                year: 1969,
                month: 12,
                day: 31,
            },
            offset: UtcOffset { minutes: 0 },
        };

        assert_eq!(
            heart_rate_samples(&mut DayRun::from_midnight(day), &items(&[(30, 70)])),
            Err(InstantOutOfRange)
        );
    }
}
