use super::{
    HeartRateRecord, MeasuredValue, RecordTime, SleepChange, SleepSlot, Spo2Record, StepRecord,
};
use crate::readings::{InstantOutOfRange, Measurement, Sample, instant_sample};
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

/// Heart-rate history (type 3) as instant samples at each record time.
pub fn heart_rate_samples(
    records: &[HeartRateRecord],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .map(|record| {
            record_sample(
                record.at,
                offset,
                Measurement::HeartRate { bpm: record.bpm },
            )
        })
        .collect()
}

/// SpO2 history (type 4) as instant samples at each record time.
pub fn spo2_samples(
    records: &[Spo2Record],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .map(|record| {
            let measurement = Measurement::OxygenSaturation {
                percent: record.percent,
            };
            record_sample(record.at, offset, measurement)
        })
        .collect()
}

/// Step history (type 1) as instant counts; the facts do not say whether a count covers the interval before or
/// after its record time.
pub fn step_samples(
    records: &[StepRecord],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .map(|record| {
            let measurement = Measurement::StepCount(u32::from(record.steps));
            record_sample(record.at, offset, measurement)
        })
        .collect()
}

/// Measured heart rates (types 131 and 254) as instant samples.
pub fn measured_heart_rate_samples(
    values: &[MeasuredValue],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    values
        .iter()
        .map(|value| {
            instant_sample(
                value.at,
                offset,
                Measurement::HeartRate { bpm: value.value },
            )
        })
        .collect()
}

/// Measured SpO2 (type 132) as instant samples.
pub fn measured_spo2_samples(
    values: &[MeasuredValue],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    values
        .iter()
        .map(|value| {
            let measurement = Measurement::OxygenSaturation {
                percent: value.value,
            };
            instant_sample(value.at, offset, measurement)
        })
        .collect()
}

fn record_sample(
    at: RecordTime,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::SleepStage;
    use crate::time::{LocalDate, LocalDateTime};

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

    const NOVEMBER_28_2026_AT_23_00: UnixSeconds = UnixSeconds(1_795_887_000);
    const NOVEMBER_29_2026_08_30_15: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 8,
        minute: 30,
        second: 15,
    };

    fn instant(at: UnixSeconds, measurement: Measurement) -> Sample {
        Sample {
            start: at,
            end: at,
            measurement,
        }
    }

    fn measured(value: u8) -> MeasuredValue {
        MeasuredValue {
            at: NOVEMBER_29_2026_08_30_15,
            value,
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

    #[test]
    fn turns_a_heart_rate_record_into_an_instant_sample() {
        let records = [HeartRateRecord {
            at: at(1_380),
            bpm: 72,
        }];

        assert_eq!(
            heart_rate_samples(&records, INDIA),
            Ok(vec![instant(
                NOVEMBER_28_2026_AT_23_00,
                Measurement::HeartRate { bpm: 72 }
            )])
        );
    }

    #[test]
    fn turns_an_spo2_record_into_an_instant_percentage() {
        let records = [Spo2Record {
            at: at(1_380),
            percent: 98,
        }];

        assert_eq!(
            spo2_samples(&records, INDIA),
            Ok(vec![instant(
                NOVEMBER_28_2026_AT_23_00,
                Measurement::OxygenSaturation { percent: 98 }
            )])
        );
    }

    #[test]
    fn turns_a_step_record_into_an_instant_count() {
        let records = [StepRecord {
            at: at(1_380),
            steps: 1_234,
            distance_centimetres: None,
            calories: None,
            active_minutes: None,
        }];

        assert_eq!(
            step_samples(&records, INDIA),
            Ok(vec![instant(
                NOVEMBER_28_2026_AT_23_00,
                Measurement::StepCount(1_234)
            )])
        );
    }

    #[test]
    fn rejects_a_record_before_1970() {
        let records = [HeartRateRecord {
            at: RecordTime {
                date: LocalDate {
                    year: 1969,
                    month: 12,
                    day: 31,
                },
                minutes: 0,
            },
            bpm: 72,
        }];

        assert_eq!(
            heart_rate_samples(&records, UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }

    #[test]
    fn turns_a_measured_heart_rate_into_an_instant_sample_to_the_second() {
        assert_eq!(
            measured_heart_rate_samples(&[measured(75)], INDIA),
            Ok(vec![instant(
                UnixSeconds(1_795_921_215),
                Measurement::HeartRate { bpm: 75 }
            )])
        );
    }

    #[test]
    fn turns_a_measured_spo2_into_an_instant_percentage() {
        assert_eq!(
            measured_spo2_samples(&[measured(97)], INDIA),
            Ok(vec![instant(
                UnixSeconds(1_795_921_215),
                Measurement::OxygenSaturation { percent: 97 }
            )])
        );
    }
}
