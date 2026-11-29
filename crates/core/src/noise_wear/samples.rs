use super::{Activity, ActivityData, HeartRate, Readings};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::ryeex_family::{
    heart_rate_measurement, oxygen_measurement, reading_samples, series_samples, sleep_samples,
    step_samples,
};
use crate::time::{UnixSeconds, UtcOffset};

const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_MINUTE: i64 = 60;
const NO_RESTING_HEART_RATE: u8 = 0;
const LOWEST_STRESS_SCORE: u32 = 1;
const HIGHEST_STRESS_SCORE: u32 = 100;

/// Steps, distance in metres, heart rate with its resting rate, SpO2, stress and sleep as samples; calories lack
/// a documented kind of energy and the other kinds a documented unit or time base.
/// `offset` is the UTC offset on the activity's day, which its zone cannot give: it does not say whether DST
/// applied. Reading offsets and step items count from the local midnight before `at`.
pub fn activity_samples(
    activity: &Activity,
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let midnight = local_midnight(activity.at, offset);
    match &activity.data {
        ActivityData::Steps(series) => step_samples(series, midnight),
        ActivityData::Distance(series) => series_samples(series, midnight, meters),
        ActivityData::HeartRate(heart_rate) => heart_rate_samples(heart_rate, midnight),
        ActivityData::Stress(stress) => {
            reading_samples(&scored(&stress.readings), midnight, stress_measurement)
        }
        ActivityData::BloodOxygen(readings) => {
            reading_samples(readings, midnight, oxygen_measurement)
        }
        ActivityData::Sleep(sleep) => sleep_samples(sleep),
        _ => Ok(Vec::new()),
    }
}

/// The readings, then the resting rate over the whole local day of the record; 0 is no rate, and a rate above 255
/// yields no sample, as for any reading.
fn heart_rate_samples(
    heart_rate: &HeartRate,
    midnight: i64,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut samples = reading_samples(&heart_rate.readings, midnight, heart_rate_measurement)?;
    let resting = u8::try_from(heart_rate.resting_bpm)
        .ok()
        .filter(|bpm| *bpm != NO_RESTING_HEART_RATE);
    if let Some(bpm) = resting {
        samples.push(Sample {
            start: instant(midnight)?,
            end: instant(midnight + SECONDS_PER_DAY)?,
            measurement: Measurement::RestingHeartRate { bpm },
        });
    }
    Ok(samples)
}

/// A score outside 1 to 100 is not a score; 0 means no reading.
fn scored(readings: &Readings) -> Readings {
    let is_score = |value: u32| (LOWEST_STRESS_SCORE..=HIGHEST_STRESS_SCORE).contains(&value);
    Readings {
        summary: readings.summary,
        items: readings
            .items
            .iter()
            .filter(|reading| is_score(reading.value))
            .copied()
            .collect(),
    }
}

fn meters(meters: u32) -> Measurement {
    Measurement::Distance { meters }
}

fn stress_measurement(score: u8) -> Measurement {
    Measurement::Stress { score }
}

fn instant(seconds: i64) -> Result<UnixSeconds, InstantOutOfRange> {
    u32::try_from(seconds)
        .map(UnixSeconds)
        .map_err(|_| InstantOutOfRange)
}

fn local_midnight(at: UnixSeconds, offset: UtcOffset) -> i64 {
    let offset_seconds = i64::from(offset.minutes) * SECONDS_PER_MINUTE;
    let local = i64::from(at.0) + offset_seconds;
    local - local.rem_euclid(SECONDS_PER_DAY) - offset_seconds
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise_wear::{
        Reading, Readings, Series, Sleep, SleepDurations, SleepSegment, Stress, Summary,
        Temperature, TimeZone,
    };
    use crate::readings::{Measurement, SleepStage};

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const MIDNIGHT_IN_INDIA: u32 = 1_795_890_600;
    const EIGHT_IN_INDIA: u32 = 1_795_919_400;

    fn activity(at: u32, data: ActivityData) -> Activity {
        Activity {
            zone: TimeZone {
                id: "Asia/Kolkata".to_string(),
                offset_seconds: 19_800,
                dst_savings_seconds: 0,
            },
            at: UnixSeconds(at),
            data,
        }
    }

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    fn steps(interval_seconds: u32, items: Vec<u32>) -> ActivityData {
        ActivityData::Steps(Series {
            interval_seconds,
            total: items.iter().sum(),
            items,
        })
    }

    fn readings(values: &[(u32, u32)]) -> Readings {
        Readings {
            summary: Summary {
                interval_seconds: 300,
                max: 0,
                min: 0,
                avg: 0,
            },
            items: values
                .iter()
                .map(|&(offset_seconds, value)| Reading {
                    offset_seconds,
                    value,
                    kind: 0,
                })
                .collect(),
        }
    }

    fn sleep(segments: &[(u32, SleepStage)]) -> ActivityData {
        ActivityData::Sleep(Sleep {
            start: UnixSeconds(MIDNIGHT_IN_INDIA),
            end: UnixSeconds(0),
            durations: SleepDurations {
                total_seconds: 0,
                deep_seconds: 0,
                light_seconds: 0,
                awake_seconds: 0,
                rem_seconds: 0,
            },
            segments: segments
                .iter()
                .map(|&(duration_seconds, stage)| SleepSegment {
                    duration_seconds,
                    stage,
                })
                .collect(),
        })
    }

    #[test]
    fn lays_step_items_end_to_end_from_local_midnight() {
        let steps = activity(EIGHT_IN_INDIA, steps(300, vec![0, 100]));

        assert_eq!(
            activity_samples(&steps, INDIA),
            Ok(vec![
                sample(
                    MIDNIGHT_IN_INDIA,
                    MIDNIGHT_IN_INDIA + 300,
                    Measurement::StepCount(0)
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 300,
                    MIDNIGHT_IN_INDIA + 600,
                    Measurement::StepCount(100)
                ),
            ])
        );
    }

    #[test]
    fn anchors_on_the_previous_local_day_west_of_greenwich() {
        let one_in_the_morning_utc = 1_795_914_000;
        let new_york = UtcOffset { minutes: -300 };
        let steps = activity(one_in_the_morning_utc, steps(300, vec![10]));

        assert_eq!(
            activity_samples(&steps, new_york).map(|samples| samples[0].start),
            Ok(UnixSeconds(1_795_842_000))
        );
    }

    #[test]
    fn places_heart_rate_readings_at_their_offset_into_the_day() {
        let heart_rate = activity(
            EIGHT_IN_INDIA,
            ActivityData::HeartRate(crate::noise_wear::HeartRate {
                readings: readings(&[(28_800, 72)]),
                resting_bpm: 0,
                resting_offset_seconds: 0,
            }),
        );

        assert_eq!(
            activity_samples(&heart_rate, INDIA),
            Ok(vec![sample(
                EIGHT_IN_INDIA,
                EIGHT_IN_INDIA + 300,
                Measurement::HeartRate { bpm: 72 }
            )])
        );
    }

    #[test]
    fn lays_distance_items_in_meters_end_to_end_from_local_midnight() {
        let distance = activity(
            EIGHT_IN_INDIA,
            ActivityData::Distance(Series {
                interval_seconds: 300,
                total: 65,
                items: vec![40, 25],
            }),
        );

        assert_eq!(
            activity_samples(&distance, INDIA),
            Ok(vec![
                sample(
                    MIDNIGHT_IN_INDIA,
                    MIDNIGHT_IN_INDIA + 300,
                    Measurement::Distance { meters: 40 }
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 300,
                    MIDNIGHT_IN_INDIA + 600,
                    Measurement::Distance { meters: 25 }
                ),
            ])
        );
    }

    #[test]
    fn gives_calories_no_samples_while_the_kind_of_energy_is_open() {
        let calories = activity(EIGHT_IN_INDIA, ActivityData::Calories(steps_series()));

        assert_eq!(activity_samples(&calories, INDIA), Ok(vec![]));
    }

    fn steps_series() -> Series {
        Series {
            interval_seconds: 300,
            total: 1_500,
            items: vec![1_500],
        }
    }

    fn stress(values: &[(u32, u32)]) -> ActivityData {
        ActivityData::Stress(Stress {
            readings: readings(values),
            level_ratios: Vec::new(),
        })
    }

    #[test]
    fn places_a_stress_score_over_its_interval_at_its_offset_into_the_day() {
        assert_eq!(
            activity_samples(&activity(EIGHT_IN_INDIA, stress(&[(28_800, 35)])), INDIA),
            Ok(vec![sample(
                EIGHT_IN_INDIA,
                EIGHT_IN_INDIA + 300,
                Measurement::Stress { score: 35 }
            )])
        );
    }

    #[test]
    fn skips_a_stress_value_of_zero_which_means_no_reading() {
        assert_eq!(
            activity_samples(&activity(EIGHT_IN_INDIA, stress(&[(28_800, 0)])), INDIA),
            Ok(vec![])
        );
    }

    #[test]
    fn skips_a_stress_value_above_one_hundred() {
        assert_eq!(
            activity_samples(&activity(EIGHT_IN_INDIA, stress(&[(28_800, 101)])), INDIA),
            Ok(vec![])
        );
    }

    #[test]
    fn keeps_a_stress_score_of_exactly_one_hundred() {
        assert_eq!(
            activity_samples(&activity(EIGHT_IN_INDIA, stress(&[(28_800, 100)])), INDIA)
                .map(|samples| samples.len()),
            Ok(1)
        );
    }

    fn heart_rate_with_resting(resting_bpm: u32) -> Activity {
        activity(
            EIGHT_IN_INDIA,
            ActivityData::HeartRate(crate::noise_wear::HeartRate {
                readings: readings(&[]),
                resting_bpm,
                resting_offset_seconds: 14_400,
            }),
        )
    }

    #[test]
    fn spreads_the_resting_heart_rate_over_the_local_day_of_the_record() {
        assert_eq!(
            activity_samples(&heart_rate_with_resting(58), INDIA),
            Ok(vec![sample(
                MIDNIGHT_IN_INDIA,
                MIDNIGHT_IN_INDIA + 86_400,
                Measurement::RestingHeartRate { bpm: 58 }
            )])
        );
    }

    #[test]
    fn skips_a_resting_heart_rate_of_zero() {
        assert_eq!(
            activity_samples(&heart_rate_with_resting(0), INDIA),
            Ok(vec![])
        );
    }

    #[test]
    fn skips_a_resting_heart_rate_beyond_a_byte() {
        assert_eq!(
            activity_samples(&heart_rate_with_resting(256), INDIA),
            Ok(vec![])
        );
    }

    #[test]
    fn turns_blood_oxygen_readings_into_saturation_and_drops_values_above_a_byte() {
        let blood_oxygen = activity(
            EIGHT_IN_INDIA,
            ActivityData::BloodOxygen(readings(&[(3_600, 97), (3_900, 300)])),
        );

        assert_eq!(
            activity_samples(&blood_oxygen, INDIA),
            Ok(vec![sample(
                MIDNIGHT_IN_INDIA + 3_600,
                MIDNIGHT_IN_INDIA + 3_900,
                Measurement::OxygenSaturation { percent: 97 }
            )])
        );
    }

    #[test]
    fn chains_sleep_segments_from_the_start_and_skips_empty_ones() {
        let night = activity(
            EIGHT_IN_INDIA,
            sleep(&[
                (3_600, SleepStage::Light),
                (0, SleepStage::Deep),
                (1_800, SleepStage::Rem),
            ]),
        );

        assert_eq!(
            activity_samples(&night, INDIA),
            Ok(vec![
                sample(
                    MIDNIGHT_IN_INDIA,
                    MIDNIGHT_IN_INDIA + 3_600,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 3_600,
                    MIDNIGHT_IN_INDIA + 5_400,
                    Measurement::Sleep(SleepStage::Rem)
                ),
            ])
        );
    }

    #[test]
    fn gives_temperature_no_samples_without_a_documented_scale() {
        let temperature = activity(
            EIGHT_IN_INDIA,
            ActivityData::Temperature(Temperature {
                summary: Summary {
                    interval_seconds: 600,
                    max: 0,
                    min: 0,
                    avg: 0,
                },
                items: vec![3_600],
            }),
        );

        assert_eq!(activity_samples(&temperature, INDIA), Ok(vec![]));
    }
}
