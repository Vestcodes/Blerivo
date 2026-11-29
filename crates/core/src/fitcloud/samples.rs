use super::{SleepChange, SleepSlot};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{UnixSeconds, UtcOffset};

const SLEEP_SLOT_SECONDS: u32 = 5 * 60;

/// Each slot covers the 5 minutes that end at its time.
pub fn sleep_slot_samples(
    slots: &[SleepSlot],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    slots
        .iter()
        .map(|slot| {
            let end = slot.ends_at.instant(offset).ok_or(InstantOutOfRange)?;
            let start = end
                .0
                .checked_sub(SLEEP_SLOT_SECONDS)
                .ok_or(InstantOutOfRange)?;
            Ok(Sample {
                start: UnixSeconds(start),
                end,
                measurement: Measurement::Sleep(slot.stage),
            })
        })
        .collect()
}

/// Each change lasts until the next one, so the last change only marks an end; a change that does not move
/// time forward yields no sample.
pub fn sleep_change_samples(
    changes: &[SleepChange],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let starts = changes
        .iter()
        .map(|change| change.starts_at.instant(offset).ok_or(InstantOutOfRange))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(changes
        .iter()
        .zip(starts.windows(2))
        .filter(|(_, span)| span[0] < span[1])
        .map(|(change, span)| Sample {
            start: span[0],
            end: span[1],
            measurement: Measurement::Sleep(change.stage),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fitcloud::RecordTime;
    use crate::readings::SleepStage;
    use crate::time::LocalDate;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_28_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 28,
    };

    fn at(minutes: u32) -> RecordTime {
        RecordTime {
            date: NOVEMBER_28_2026,
            minutes,
        }
    }

    fn change(minutes: u32, stage: SleepStage) -> SleepChange {
        SleepChange {
            starts_at: at(minutes),
            stage,
        }
    }

    #[test]
    fn ends_each_sleep_slot_at_its_record_time() {
        let slots = [SleepSlot {
            ends_at: at(1_410),
            stage: SleepStage::Light,
        }];

        assert_eq!(
            sleep_slot_samples(&slots, INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_888_500),
                end: UnixSeconds(1_795_888_800),
                measurement: Measurement::Sleep(SleepStage::Light),
            }])
        );
    }

    #[test]
    fn rejects_a_slot_that_would_start_before_1970() {
        let slots = [SleepSlot {
            ends_at: RecordTime {
                date: LocalDate {
                    year: 1970,
                    month: 1,
                    day: 1,
                },
                minutes: 3,
            },
            stage: SleepStage::Light,
        }];

        assert_eq!(
            sleep_slot_samples(&slots, UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }

    #[test]
    fn runs_each_change_until_the_next_across_midnight() {
        let changes = [
            change(1_400, SleepStage::Awake),
            change(1_420, SleepStage::Light),
            change(1_470, SleepStage::Awake),
        ];

        assert_eq!(
            sleep_change_samples(&changes, INDIA),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_888_200),
                    end: UnixSeconds(1_795_889_400),
                    measurement: Measurement::Sleep(SleepStage::Awake),
                },
                Sample {
                    start: UnixSeconds(1_795_889_400),
                    end: UnixSeconds(1_795_892_400),
                    measurement: Measurement::Sleep(SleepStage::Light),
                },
            ])
        );
    }

    #[test]
    fn skips_a_change_that_does_not_move_time_forward() {
        let changes = [
            change(1_420, SleepStage::Light),
            change(1_420, SleepStage::Deep),
        ];

        assert_eq!(sleep_change_samples(&changes, INDIA), Ok(vec![]));
    }

    #[test]
    fn rejects_a_change_before_1970() {
        let changes = [SleepChange {
            starts_at: RecordTime {
                date: LocalDate {
                    year: 1969,
                    month: 12,
                    day: 31,
                },
                minutes: 0,
            },
            stage: SleepStage::Awake,
        }];

        assert_eq!(
            sleep_change_samples(&changes, UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }
}
