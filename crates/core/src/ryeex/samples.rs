use super::{HealthData, HealthRecord};
use crate::readings::{InstantOutOfRange, Measurement, Sample, day_long_sample};
use crate::ryeex_family::{
    energy_samples, heart_rate_measurement, oxygen_measurement, reading_samples, series_samples,
    sleep_samples, step_samples, stress_samples,
};
use crate::time::{LocalDay, UtcOffset};

const NO_RESTING_RATE: u8 = 0;

/// Steps, distance, calories as energy burned of unstated kind, heart rate with its resting rate, SpO2, stress and
/// sleep as samples; temperature lacks a documented unit, time base or meaning and is left out.
/// `offset` is the phone zone's UTC offset on the record's date, the zone the vendor app reads it in.
pub fn health_samples(
    record: &HealthRecord,
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let day = LocalDay {
        date: record.date,
        offset,
    };
    let midnight = i64::from(day.instant(0).ok_or(InstantOutOfRange)?.0);
    match &record.data {
        HealthData::Steps(series) => step_samples(series, midnight),
        HealthData::Distance(series) => series_samples(series, midnight, meters),
        HealthData::Calories(series) => energy_samples(series, midnight),
        HealthData::HeartRate(heart_rate) => {
            let mut samples =
                reading_samples(&heart_rate.readings, midnight, heart_rate_measurement)?;
            samples.extend(resting_sample(heart_rate.resting_bpm, day)?);
            Ok(samples)
        }
        HealthData::BloodOxygen(readings) => {
            reading_samples(readings, midnight, oxygen_measurement)
        }
        HealthData::Stress(stress) => stress_samples(&stress.readings, midnight),
        HealthData::Sleep(sleep) => sleep_samples(sleep),
        _ => Ok(Vec::new()),
    }
}

fn meters(meters: u32) -> Measurement {
    Measurement::Distance { meters }
}

/// The resting rate covers the record's whole day: the watch gives no time for it. An absent rate reads as 0.
fn resting_sample(bpm: u32, day: LocalDay) -> Result<Option<Sample>, InstantOutOfRange> {
    let Some(bpm) = u8::try_from(bpm).ok().filter(|&bpm| bpm != NO_RESTING_RATE) else {
        return Ok(None);
    };
    day_long_sample(day, Measurement::RestingHeartRate { bpm }).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::{Measurement, SleepStage};
    use crate::ryeex::{
        HeartRate, Reading, Readings, Series, Sleep, SleepDurations, SleepSegment, Stress, Summary,
    };
    use crate::time::{LocalDate, UnixSeconds};

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };
    const MIDNIGHT_IN_INDIA: u32 = 1_795_890_600;
    const EIGHT_IN_INDIA: u32 = 1_795_919_400;

    fn record(data: HealthData) -> HealthRecord {
        HealthRecord {
            zone_id: "Asia/Kolkata".to_string(),
            date: NOVEMBER_29_2026,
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
                    kind: 1,
                })
                .collect(),
        }
    }

    fn steps(items: Vec<u32>) -> HealthData {
        HealthData::Steps(Series {
            interval_seconds: 300,
            total: items.iter().sum(),
            items,
        })
    }

    #[test]
    fn lays_step_items_end_to_end_from_the_dates_local_midnight() {
        assert_eq!(
            health_samples(&record(steps(vec![0, 100])), INDIA),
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
    fn lays_distance_items_in_metres_like_the_steps() {
        let distance = record(HealthData::Distance(Series {
            interval_seconds: 300,
            total: 12,
            items: vec![0, 12],
        }));

        assert_eq!(
            health_samples(&distance, INDIA).map(|samples| samples[1]),
            Ok(sample(
                MIDNIGHT_IN_INDIA + 300,
                MIDNIGHT_IN_INDIA + 600,
                Measurement::Distance { meters: 12 }
            ))
        );
    }

    #[test]
    fn gives_calories_as_energy_burned_of_unstated_kind() {
        let calories = record(HealthData::Calories(Series {
            interval_seconds: 300,
            total: 5_000,
            items: vec![5_000],
        }));

        assert_eq!(
            health_samples(&calories, INDIA),
            Ok(vec![sample(
                MIDNIGHT_IN_INDIA,
                MIDNIGHT_IN_INDIA + 300,
                Measurement::EnergyBurned { joules: 20_920 }
            )])
        );
    }

    #[test]
    fn anchors_on_the_dates_midnight_west_of_greenwich() {
        let new_york = UtcOffset { minutes: -300 };

        assert_eq!(
            health_samples(&record(steps(vec![10])), new_york).map(|samples| samples[0].start),
            Ok(UnixSeconds(1_795_928_400))
        );
    }

    #[test]
    fn spans_the_whole_day_with_the_resting_heart_rate() {
        let heart_rate = record(HealthData::HeartRate(HeartRate {
            readings: readings(&[]),
            resting_bpm: 58,
            resting_offset_seconds: 14_400,
        }));

        assert_eq!(
            health_samples(&heart_rate, INDIA),
            Ok(vec![sample(
                MIDNIGHT_IN_INDIA,
                MIDNIGHT_IN_INDIA + 86_400,
                Measurement::RestingHeartRate { bpm: 58 }
            )])
        );
    }

    #[test]
    fn places_heart_rate_readings_at_their_offset_into_the_day() {
        let heart_rate = record(HealthData::HeartRate(HeartRate {
            readings: readings(&[(28_800, 72)]),
            resting_bpm: 0,
            resting_offset_seconds: 0,
        }));

        assert_eq!(
            health_samples(&heart_rate, INDIA),
            Ok(vec![sample(
                EIGHT_IN_INDIA,
                EIGHT_IN_INDIA + 300,
                Measurement::HeartRate { bpm: 72 }
            )])
        );
    }

    #[test]
    fn turns_blood_oxygen_readings_into_saturation() {
        let blood_oxygen = record(HealthData::BloodOxygen(readings(&[(3_600, 97)])));

        assert_eq!(
            health_samples(&blood_oxygen, INDIA),
            Ok(vec![sample(
                MIDNIGHT_IN_INDIA + 3_600,
                MIDNIGHT_IN_INDIA + 3_900,
                Measurement::OxygenSaturation { percent: 97 }
            )])
        );
    }

    #[test]
    fn chains_sleep_segments_from_the_start_time() {
        let night = record(HealthData::Sleep(Sleep {
            start: UnixSeconds(MIDNIGHT_IN_INDIA),
            end: UnixSeconds(MIDNIGHT_IN_INDIA + 5_400),
            durations: SleepDurations {
                total_seconds: 5_400,
                deep_seconds: 3_600,
                light_seconds: 0,
                awake_seconds: 0,
                rem_seconds: 1_800,
            },
            segments: vec![
                SleepSegment {
                    duration_seconds: 3_600,
                    stage: SleepStage::Deep,
                },
                SleepSegment {
                    duration_seconds: 1_800,
                    stage: SleepStage::Rem,
                },
            ],
        }));

        assert_eq!(
            health_samples(&night, INDIA),
            Ok(vec![
                sample(
                    MIDNIGHT_IN_INDIA,
                    MIDNIGHT_IN_INDIA + 3_600,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 3_600,
                    MIDNIGHT_IN_INDIA + 5_400,
                    Measurement::Sleep(SleepStage::Rem)
                ),
            ])
        );
    }

    fn stress(values: &[(u32, u32)]) -> HealthRecord {
        record(HealthData::Stress(Stress {
            readings: readings(values),
            level_ratios: vec![],
        }))
    }

    #[test]
    fn places_a_stress_score_over_its_interval_at_its_offset_into_the_day() {
        assert_eq!(
            health_samples(&stress(&[(28_800, 40)]), INDIA),
            Ok(vec![sample(
                EIGHT_IN_INDIA,
                EIGHT_IN_INDIA + 300,
                Measurement::Stress { score: 40 }
            )])
        );
    }

    #[test]
    fn skips_a_stress_value_of_zero_which_means_no_reading() {
        assert_eq!(health_samples(&stress(&[(28_800, 0)]), INDIA), Ok(vec![]));
    }

    #[test]
    fn skips_a_stress_value_above_one_hundred() {
        assert_eq!(health_samples(&stress(&[(28_800, 101)]), INDIA), Ok(vec![]));
    }

    #[test]
    fn keeps_the_stress_scores_one_and_one_hundred() {
        assert_eq!(
            health_samples(&stress(&[(0, 1), (300, 100)]), INDIA).map(|samples| samples.len()),
            Ok(2)
        );
    }

    #[test]
    fn rejects_a_date_before_1970() {
        let old = HealthRecord {
            date: LocalDate {
                year: 1969,
                month: 12,
                day: 31,
            },
            ..record(steps(vec![1]))
        };

        assert_eq!(
            health_samples(&old, UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }
}
