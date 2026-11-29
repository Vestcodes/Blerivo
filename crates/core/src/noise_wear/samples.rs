use super::{Activity, ActivityData, Readings, Series, Sleep};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{UnixSeconds, UtcOffset};

const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_MINUTE: i64 = 60;

/// Steps, heart rate, SpO2 and sleep as samples; the other kinds lack a documented unit or time base.
/// `offset` is the UTC offset on the activity's day, which its zone cannot give: it does not say whether DST
/// applied. Reading offsets and step items count from the local midnight before `at`.
pub fn activity_samples(
    activity: &Activity,
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let midnight = local_midnight(activity.at, offset);
    match &activity.data {
        ActivityData::Steps(series) => step_samples(series, midnight),
        ActivityData::HeartRate(heart_rate) => {
            reading_samples(&heart_rate.readings, midnight, heart_rate_measurement)
        }
        ActivityData::BloodOxygen(readings) => {
            reading_samples(readings, midnight, oxygen_measurement)
        }
        ActivityData::Sleep(sleep) => sleep_samples(sleep),
        _ => Ok(Vec::new()),
    }
}

/// Item `i` covers `[i × interval, (i + 1) × interval)`; without an interval the items have no time.
fn step_samples(series: &Series, midnight: i64) -> Result<Vec<Sample>, InstantOutOfRange> {
    let interval = i64::from(series.interval_seconds);
    if interval == 0 {
        return Ok(Vec::new());
    }
    (0..)
        .zip(&series.items)
        .map(|(index, &steps)| {
            span(
                midnight + index * interval,
                interval,
                Measurement::StepCount(steps),
            )
        })
        .collect()
}

/// Each reading lasts one interval from its offset; a value above 255 yields no sample.
fn reading_samples(
    readings: &Readings,
    midnight: i64,
    measurement: fn(u8) -> Measurement,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let interval = i64::from(readings.summary.interval_seconds);
    readings
        .items
        .iter()
        .filter_map(|reading| {
            u8::try_from(reading.value).ok().map(|value| {
                span(
                    midnight + i64::from(reading.offset_seconds),
                    interval,
                    measurement(value),
                )
            })
        })
        .collect()
}

fn heart_rate_measurement(bpm: u8) -> Measurement {
    Measurement::HeartRate { bpm }
}

fn oxygen_measurement(percent: u8) -> Measurement {
    Measurement::OxygenSaturation { percent }
}

/// Segments follow each other from the sleep's start; an empty segment yields no sample.
fn sleep_samples(sleep: &Sleep) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut start = i64::from(sleep.start.0);
    let mut samples = Vec::new();
    for segment in sleep.segments.iter() {
        let duration = i64::from(segment.duration_seconds);
        if duration > 0 {
            samples.push(span(start, duration, Measurement::Sleep(segment.stage))?);
        }
        start += duration;
    }
    Ok(samples)
}

fn local_midnight(at: UnixSeconds, offset: UtcOffset) -> i64 {
    let offset_seconds = i64::from(offset.minutes) * SECONDS_PER_MINUTE;
    let local = i64::from(at.0) + offset_seconds;
    local - local.rem_euclid(SECONDS_PER_DAY) - offset_seconds
}

fn span(start: i64, length: i64, measurement: Measurement) -> Result<Sample, InstantOutOfRange> {
    Ok(Sample {
        start: instant(start)?,
        end: instant(start + length)?,
        measurement,
    })
}

fn instant(seconds: i64) -> Result<UnixSeconds, InstantOutOfRange> {
    u32::try_from(seconds)
        .map(UnixSeconds)
        .map_err(|_| InstantOutOfRange)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise_wear::{
        Reading, SleepDurations, SleepSegment, Summary, Temperature, TimeZone,
    };
    use crate::readings::SleepStage;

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
    fn gives_steps_without_an_interval_no_time() {
        let steps = activity(EIGHT_IN_INDIA, steps(0, vec![10]));

        assert_eq!(activity_samples(&steps, INDIA), Ok(vec![]));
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

    #[test]
    fn rejects_a_reading_past_2106() {
        let late = activity(
            u32::MAX,
            ActivityData::BloodOxygen(readings(&[(86_399, 97)])),
        );

        assert_eq!(
            activity_samples(&late, UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }
}
