use super::BloodPressureRecord;
use super::records::{ActivityItem, BodyTemperatureItem, OffsetValue, SleepItem};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, SleepStage, day_long_sample, divide_rounding_half_up,
    instant_sample, joules_from_kilocalories,
};
use crate::time::{LocalDay, UnixSeconds, UtcOffset};

const OFFSETS_WITHOUT_SAMPLE: [u8; 2] = [0, 255];
const CARRIED_OFFSET: u32 = 255;
const ACTIVITY_ITEM_MINUTES: u32 = 15;
const SECONDS_PER_MINUTE: u32 = 60;
const NO_RESTING_RATE: u8 = 0;
const NO_READING: u8 = 0;
const CENTI_CELSIUS_PER_DECI_CELSIUS: u32 = 10;

/// A stored blood pressure at its wall-clock time, which the facts say to read as the watch's local time; a pair with
/// a zero, or whose systolic value does not exceed the diastolic one, is no reading.
pub(super) fn blood_pressure_sample(
    record: &BloodPressureRecord,
    offset: UtcOffset,
) -> Result<Option<Sample>, InstantOutOfRange> {
    let (Ok(systolic_mmhg), Ok(diastolic_mmhg)) = (
        u16::try_from(record.systolic_mmhg),
        u16::try_from(record.diastolic_mmhg),
    ) else {
        return Ok(None);
    };
    if diastolic_mmhg == 0 || systolic_mmhg <= diastolic_mmhg {
        return Ok(None);
    }
    let measurement = Measurement::BloodPressure {
        systolic_mmhg,
        diastolic_mmhg,
    };
    instant_sample(record.at, offset, measurement).map(Some)
}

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
    offset_samples(run, items, at_minute, |score| Measurement::Stress { score })
}

/// SpO2 offsets count minutes.
pub(super) fn spo2_samples(
    run: &mut DayRun,
    items: &[OffsetValue],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    offset_samples(run, items, at_minute, |percent| {
        Measurement::OxygenSaturation { percent }
    })
}

/// Respiratory-rate offsets count minutes and the value is breaths per minute; a value of 0 is no reading, but its
/// offset still counts.
pub(super) fn respiratory_rate_samples(
    run: &mut DayRun,
    items: &[OffsetValue],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    placed_samples(run, offset_pairs(items), at_minute, |breaths_per_minute| {
        reading(breaths_per_minute, |breaths_per_minute| {
            Measurement::RespiratoryRate { breaths_per_minute }
        })
    })
}

/// HRV offsets count minutes and the value is milliseconds, of a method the watch does not name; a value of 0 is no
/// reading, but its offset still counts.
pub(super) fn heart_rate_variability_samples(
    run: &mut DayRun,
    items: &[OffsetValue],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    placed_samples(run, offset_pairs(items), at_minute, |milliseconds| {
        reading(milliseconds, |milliseconds| {
            Measurement::HeartRateVariability {
                milliseconds: u16::from(milliseconds),
            }
        })
    })
}

/// Body temperature offsets count minutes and the value is hundredths of a degree, rounded half up to tenths; a
/// value of 0 or below is no reading, but its offset still counts.
pub(super) fn body_temperature_samples(
    run: &mut DayRun,
    items: &[BodyTemperatureItem],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let pairs = items.iter().map(|item| (item.offset, item.centi_celsius));
    placed_samples(run, pairs, at_minute, skin_temperature)
}

fn skin_temperature(centi_celsius: i16) -> Option<Measurement> {
    let centi_celsius = u32::try_from(centi_celsius)
        .ok()
        .filter(|&value| value > 0)?;
    let deci_celsius = divide_rounding_half_up(centi_celsius, CENTI_CELSIUS_PER_DECI_CELSIUS);
    Some(Measurement::SkinTemperature {
        deci_celsius: u16::try_from(deci_celsius).expect("an i16 in tenths fits a u16"),
    })
}

fn reading(value: u8, measurement: impl Fn(u8) -> Measurement) -> Option<Measurement> {
    (value != NO_READING).then(|| measurement(value))
}

fn offset_pairs(items: &[OffsetValue]) -> impl Iterator<Item = (u8, u8)> + '_ {
    items.iter().map(|item| (item.offset, item.value))
}

/// Where the next sleep item of a night starts; the items lie end to end from the fall-asleep time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NightRun {
    next_start: UnixSeconds,
}

impl NightRun {
    pub(super) fn starting_at(fall_asleep: UnixSeconds) -> Self {
        NightRun {
            next_start: fall_asleep,
        }
    }
}

/// An item lasts its duration in minutes; an empty one yields no sample.
pub(super) fn sleep_samples(
    run: &mut NightRun,
    items: &[SleepItem],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut samples = Vec::new();
    for item in items {
        let start = run.next_start;
        let end = start
            .0
            .checked_add(u32::from(item.duration) * SECONDS_PER_MINUTE)
            .map(UnixSeconds)
            .ok_or(InstantOutOfRange)?;
        run.next_start = end;
        if item.duration > 0 {
            samples.push(Sample {
                start,
                end,
                measurement: Measurement::Sleep(sleep_stage(item.stage)),
            });
        }
    }
    Ok(samples)
}

/// 1 awake, 2 light, 3 deep, 4 REM.
fn sleep_stage(code: u8) -> SleepStage {
    match code {
        1 => SleepStage::Awake,
        2 => SleepStage::Light,
        3 => SleepStage::Deep,
        4 => SleepStage::Rem,
        other => SleepStage::Unknown(other),
    }
}

fn offset_samples(
    run: &mut DayRun,
    items: &[OffsetValue],
    instant: impl Fn(LocalDay, u32) -> Option<UnixSeconds>,
    measurement: impl Fn(u8) -> Measurement,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    placed_samples(run, offset_pairs(items), instant, |value| {
        Some(measurement(value))
    })
}

/// Every item moves the run on; only those whose value makes a measurement yield a sample.
fn placed_samples<Value>(
    run: &mut DayRun,
    items: impl Iterator<Item = (u8, Value)>,
    instant: impl Fn(LocalDay, u32) -> Option<UnixSeconds>,
    measurement: impl Fn(Value) -> Option<Measurement>,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut samples = Vec::new();
    for (offset, value) in items {
        let Some(reached) = run.place(offset) else {
            continue;
        };
        let Some(measurement) = measurement(value) else {
            continue;
        };
        let at = instant(run.day, reached).ok_or(InstantOutOfRange)?;
        samples.push(Sample {
            start: at,
            end: at,
            measurement,
        });
    }
    Ok(samples)
}

fn at_minute(day: LocalDay, minutes: u32) -> Option<UnixSeconds> {
    day.instant(minutes)
}

fn at_second(day: LocalDay, seconds: u32) -> Option<UnixSeconds> {
    let midnight = day.instant(0)?;
    midnight.0.checked_add(seconds).map(UnixSeconds)
}

/// Steps, distance and active energy of item n, which covers the 15 minutes from 00:00 + 15n, as NoiseFit places them; the head's interval field is ignored.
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
            let slot = |measurement| Sample {
                start,
                end: UnixSeconds(end),
                measurement,
            };
            Ok([
                slot(Measurement::StepCount(u32::from(item.steps))),
                slot(Measurement::Distance {
                    meters: u32::from(item.distance_meters),
                }),
                slot(Measurement::ActiveEnergy {
                    joules: joules_from_kilocalories(item.activity_kilocalories.into()),
                }),
            ])
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|slots| slots.concat())
}

/// The head's resting rate spans its local day; 0 is read as none.
pub(super) fn resting_heart_rate_sample(
    day: LocalDay,
    bpm: u8,
) -> Option<Result<Sample, InstantOutOfRange>> {
    (bpm != NO_RESTING_RATE).then(|| day_long_sample(day, Measurement::RestingHeartRate { bpm }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, LocalDateTime};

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

    fn activity(readings: &[(u16, u16, u8)]) -> Vec<ActivityItem> {
        readings
            .iter()
            .map(
                |&(steps, distance_meters, activity_kilocalories)| ActivityItem {
                    steps,
                    exercise_minutes: 0,
                    activity_kilocalories,
                    rest_calories: 0,
                    distance_meters,
                    stand_time: 0,
                    wear_time: 0,
                },
            )
            .collect()
    }

    fn steps(counts: &[u16]) -> Vec<ActivityItem> {
        let readings: Vec<_> = counts.iter().map(|&steps| (steps, 0, 0)).collect();
        activity(&readings)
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

    fn temperatures(readings: &[(u8, i16)]) -> Vec<BodyTemperatureItem> {
        readings
            .iter()
            .map(|&(offset, centi_celsius)| BodyTemperatureItem {
                offset,
                centi_celsius,
            })
            .collect()
    }

    #[test]
    fn sums_respiratory_rate_gaps_in_minutes_from_local_midnight() {
        assert_eq!(
            respiratory_rate_samples(&mut run(), &items(&[(20, 16), (30, 14)])),
            Ok(vec![
                at(
                    1_795_891_800,
                    Measurement::RespiratoryRate {
                        breaths_per_minute: 16
                    }
                ),
                at(
                    1_795_893_600,
                    Measurement::RespiratoryRate {
                        breaths_per_minute: 14
                    }
                ),
            ])
        );
    }

    #[test]
    fn skips_a_respiratory_rate_of_zero_but_counts_its_offset() {
        assert_eq!(
            respiratory_rate_samples(&mut run(), &items(&[(20, 0), (30, 14)])),
            Ok(vec![at(
                1_795_893_600,
                Measurement::RespiratoryRate {
                    breaths_per_minute: 14
                }
            )])
        );
    }

    #[test]
    fn sums_hrv_gaps_in_minutes_from_local_midnight() {
        assert_eq!(
            heart_rate_variability_samples(&mut run(), &items(&[(30, 45), (15, 38)])),
            Ok(vec![
                at(
                    1_795_892_400,
                    Measurement::HeartRateVariability { milliseconds: 45 }
                ),
                at(
                    1_795_893_300,
                    Measurement::HeartRateVariability { milliseconds: 38 }
                ),
            ])
        );
    }

    #[test]
    fn skips_an_hrv_of_zero_but_counts_its_offset() {
        assert_eq!(
            heart_rate_variability_samples(&mut run(), &items(&[(30, 0), (15, 38)])),
            Ok(vec![at(
                1_795_893_300,
                Measurement::HeartRateVariability { milliseconds: 38 }
            )])
        );
    }

    #[test]
    fn rounds_a_body_temperature_half_up_to_tenths() {
        assert_eq!(
            body_temperature_samples(&mut run(), &temperatures(&[(30, 3_455)])),
            Ok(vec![at(
                1_795_892_400,
                Measurement::SkinTemperature { deci_celsius: 346 }
            )])
        );
    }

    #[test]
    fn rounds_a_body_temperature_just_under_the_half_down() {
        assert_eq!(
            body_temperature_samples(&mut run(), &temperatures(&[(30, 3_449)])),
            Ok(vec![at(
                1_795_892_400,
                Measurement::SkinTemperature { deci_celsius: 345 }
            )])
        );
    }

    #[test]
    fn skips_a_body_temperature_of_zero_or_below_but_counts_its_offset() {
        assert_eq!(
            body_temperature_samples(
                &mut run(),
                &temperatures(&[(30, 0), (30, -120), (60, 3_412)])
            ),
            Ok(vec![at(
                1_795_897_800,
                Measurement::SkinTemperature { deci_celsius: 341 }
            )])
        );
    }

    #[test]
    fn places_activity_items_in_15_minute_slots_from_local_midnight() {
        let slot = |start: u32, count| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + 900),
            measurement: Measurement::StepCount(count),
        };

        let slots = activity_samples(&mut run(), &steps(&[100, 0, 250]));

        assert_eq!(
            slots.map(|samples| samples.into_iter().step_by(3).collect::<Vec<_>>()),
            Ok(vec![
                slot(1_795_890_600, 100),
                slot(1_795_891_500, 0),
                slot(1_795_892_400, 250),
            ])
        );
    }

    #[test]
    fn turns_an_activity_item_into_metres_over_its_slot() {
        assert_eq!(
            activity_samples(&mut run(), &activity(&[(100, 90, 15)])).map(|samples| samples[1]),
            Ok(Sample {
                start: UnixSeconds(1_795_890_600),
                end: UnixSeconds(1_795_891_500),
                measurement: Measurement::Distance { meters: 90 },
            })
        );
    }

    #[test]
    fn turns_an_activity_item_into_kilocalories_over_its_slot() {
        assert_eq!(
            activity_samples(&mut run(), &activity(&[(100, 90, 15)])).map(|samples| samples[2]),
            Ok(Sample {
                start: UnixSeconds(1_795_890_600),
                end: UnixSeconds(1_795_891_500),
                measurement: Measurement::ActiveEnergy { joules: 62_760 },
            })
        );
    }

    #[test]
    fn keeps_the_widest_distance_and_energy_an_item_can_hold() {
        assert_eq!(
            activity_samples(&mut run(), &activity(&[(0, 65_535, 255)]))
                .map(|samples| (samples[1].measurement, samples[2].measurement)),
            Ok((
                Measurement::Distance { meters: 65_535 },
                Measurement::ActiveEnergy { joules: 1_066_920 }
            ))
        );
    }

    #[test]
    fn spans_the_head_s_local_day_with_its_resting_rate() {
        assert_eq!(
            resting_heart_rate_sample(NOVEMBER_29_2026_IN_INDIA, 58),
            Some(Ok(Sample {
                start: UnixSeconds(1_795_890_600),
                end: UnixSeconds(1_795_977_000),
                measurement: Measurement::RestingHeartRate { bpm: 58 },
            }))
        );
    }

    #[test]
    fn reads_a_resting_rate_of_zero_as_none() {
        assert_eq!(
            resting_heart_rate_sample(NOVEMBER_29_2026_IN_INDIA, 0),
            None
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

    fn night(items: &[(u8, u8)]) -> Vec<SleepItem> {
        items
            .iter()
            .map(|&(stage, duration)| SleepItem { stage, duration })
            .collect()
    }

    fn sleeping(start: u32, end: u32, stage: SleepStage) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        }
    }

    #[test]
    fn lays_sleep_items_end_to_end_from_the_fall_asleep_time() {
        let mut run = NightRun::starting_at(UnixSeconds(1_000));

        assert_eq!(
            sleep_samples(&mut run, &night(&[(2, 1), (3, 2)])),
            Ok(vec![
                sleeping(1_000, 1_060, SleepStage::Light),
                sleeping(1_060, 1_180, SleepStage::Deep),
            ])
        );
    }

    #[test]
    fn maps_stage_codes_1_to_4_to_awake_light_deep_and_rem() {
        let mut run = NightRun::starting_at(UnixSeconds(0));
        let stages =
            sleep_samples(&mut run, &night(&[(1, 1), (2, 1), (3, 1), (4, 1)])).map(|samples| {
                samples
                    .iter()
                    .map(|sample| sample.measurement)
                    .collect::<Vec<_>>()
            });

        assert_eq!(
            stages,
            Ok(vec![
                Measurement::Sleep(SleepStage::Awake),
                Measurement::Sleep(SleepStage::Light),
                Measurement::Sleep(SleepStage::Deep),
                Measurement::Sleep(SleepStage::Rem),
            ])
        );
    }

    #[test]
    fn keeps_a_stage_code_the_facts_do_not_name() {
        let mut run = NightRun::starting_at(UnixSeconds(0));

        assert_eq!(
            sleep_samples(&mut run, &night(&[(9, 1)])),
            Ok(vec![sleeping(0, 60, SleepStage::Unknown(9))])
        );
    }

    #[test]
    fn yields_no_sample_for_an_item_of_zero_minutes() {
        let mut run = NightRun::starting_at(UnixSeconds(0));

        assert_eq!(sleep_samples(&mut run, &night(&[(2, 0)])), Ok(vec![]));
    }

    #[test]
    fn places_spo2_gaps_in_minutes_from_local_midnight() {
        assert_eq!(
            spo2_samples(&mut run(), &items(&[(30, 97)])),
            Ok(vec![at(
                1_795_892_400,
                Measurement::OxygenSaturation { percent: 97 }
            )])
        );
    }

    fn blood_pressure_at_8_30(systolic_mmhg: u32, diastolic_mmhg: u32) -> BloodPressureRecord {
        BloodPressureRecord {
            at: LocalDateTime {
                year: 2026,
                month: 11,
                day: 29,
                hour: 8,
                minute: 30,
                second: 0,
            },
            pulse_bpm: 70,
            systolic_mmhg,
            diastolic_mmhg,
        }
    }

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    #[test]
    fn places_a_blood_pressure_at_its_local_time() {
        assert_eq!(
            blood_pressure_sample(&blood_pressure_at_8_30(121, 79), INDIA),
            Ok(Some(Sample {
                start: UnixSeconds(1_795_921_200),
                end: UnixSeconds(1_795_921_200),
                measurement: Measurement::BloodPressure {
                    systolic_mmhg: 121,
                    diastolic_mmhg: 79
                },
            }))
        );
    }

    #[test]
    fn skips_a_blood_pressure_with_a_zero() {
        assert_eq!(
            blood_pressure_sample(&blood_pressure_at_8_30(120, 0), INDIA),
            Ok(None)
        );
    }

    #[test]
    fn skips_a_blood_pressure_whose_systolic_equals_the_diastolic() {
        assert_eq!(
            blood_pressure_sample(&blood_pressure_at_8_30(80, 80), INDIA),
            Ok(None)
        );
    }

    #[test]
    fn skips_a_blood_pressure_whose_systolic_is_below_the_diastolic() {
        assert_eq!(
            blood_pressure_sample(&blood_pressure_at_8_30(70, 90), INDIA),
            Ok(None)
        );
    }

    #[test]
    fn skips_a_blood_pressure_too_large_for_u16() {
        assert_eq!(
            blood_pressure_sample(&blood_pressure_at_8_30(70_000, 80), INDIA),
            Ok(None)
        );
    }
}
