use std::ops::{RangeFrom, RangeInclusive};

use super::Error;
use super::records::{DailyActivity, HeartRateDay, SleepRecord, Spo2Day, SpotSpo2, StressDay};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, day_long_sample, joules_from_kilocalories,
};
use crate::time::{LocalDay, UtcOffset};
use crate::zh_common::DaySlots;

const MINUTES_PER_HOUR: u32 = 60;
const NOTHING_IN_THE_HOUR: u16 = 0;
/// 0 and 255 mean the slot holds no heart rate.
const HEART_RATE_READINGS: RangeInclusive<u8> = 1..=254;
/// 0 means the slot holds no reading.
const READINGS: RangeFrom<u8> = 1..;
/// A stress score runs 0 to 100, and 0 means the slot holds no reading.
const STRESS_SCORES: RangeInclusive<u8> = 1..=100;
/// The facts give the breath rate's unit by its field name only; this is the plausible breaths per minute.
const BREATHS_PER_MINUTE: RangeInclusive<f32> = 4.0..=60.0;
const ROUNDING_HALF: f32 = 0.5;

impl DailyActivity {
    /// The steps, then the distance in metres, then the energy in kilocalories of each hour of the record's local
    /// day; hours with none of a kind are left out of it.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.recorded_at.date(),
            offset,
        };
        Ok([
            hourly_samples(day, &self.hourly_steps, Measurement::StepCount)?,
            hourly_samples(day, &self.hourly_distance, |meters| Measurement::Distance {
                meters,
            })?,
            hourly_samples(day, &self.hourly_calories, |kilocalories| {
                Measurement::ActiveEnergy {
                    joules: joules_from_kilocalories(kilocalories),
                }
            })?,
        ]
        .concat())
    }
}

fn hourly_samples(
    day: LocalDay,
    hourly: &[u16],
    measurement: fn(u32) -> Measurement,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    (0..)
        .zip(hourly)
        .filter(|&(_, &amount)| amount != NOTHING_IN_THE_HOUR)
        .map(|(hour, &amount)| {
            Ok(Sample {
                start: day
                    .instant(hour * MINUTES_PER_HOUR)
                    .ok_or(InstantOutOfRange)?,
                end: day
                    .instant((hour + 1) * MINUTES_PER_HOUR)
                    .ok_or(InstantOutOfRange)?,
                measurement: measurement(u32::from(amount)),
            })
        })
        .collect()
}

impl HeartRateDay {
    /// The slots with a reading, then the day's resting rate over the whole local day.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let slots = DaySlots::of_minutes(self.recorded_at, offset, u32::from(self.frequency));
        let mut samples = slots.samples(self.bpm.iter().map(|&bpm| {
            HEART_RATE_READINGS
                .contains(&bpm)
                .then_some(Measurement::HeartRate { bpm })
        }))?;
        samples.extend(self.resting_sample(offset)?);
        Ok(samples)
    }

    fn resting_sample(&self, offset: UtcOffset) -> Result<Option<Sample>, InstantOutOfRange> {
        if !HEART_RATE_READINGS.contains(&self.resting_bpm) {
            return Ok(None);
        }
        let day = LocalDay {
            date: self.recorded_at.date(),
            offset,
        };
        day_long_sample(
            day,
            Measurement::RestingHeartRate {
                bpm: self.resting_bpm,
            },
        )
        .map(Some)
    }
}

impl SleepRecord {
    /// The stage spans, then the session's average breath rate over its whole span, when it is plausible.
    pub fn samples(&self) -> Vec<Sample> {
        let mut samples = self.session.samples();
        samples.extend(self.respiratory_sample());
        samples
    }

    fn respiratory_sample(&self) -> Option<Sample> {
        let rate = self.average_breath_rate;
        BREATHS_PER_MINUTE.contains(&rate).then_some(Sample {
            start: self.session.starts_at,
            end: self.session.ends_at,
            measurement: Measurement::RespiratoryRate {
                breaths_per_minute: (rate + ROUNDING_HALF) as u8,
            },
        })
    }
}

impl Spo2Day {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let slots = DaySlots::of_minutes(self.recorded_at, offset, u32::from(self.frequency));
        slots.samples(self.percent.iter().map(|&percent| {
            READINGS
                .contains(&percent)
                .then_some(Measurement::OxygenSaturation { percent })
        }))
    }
}

impl StressDay {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let slots = DaySlots::of_minutes(self.recorded_at, offset, u32::from(self.frequency));
        slots.samples(self.values.iter().map(|&score| {
            STRESS_SCORES
                .contains(&score)
                .then_some(Measurement::Stress { score })
        }))
    }
}

impl SpotSpo2 {
    pub fn sample(&self) -> Result<Sample, Error> {
        let percent = u8::try_from(self.percent).map_err(|_| Error::ValueOutOfRange {
            field: "history_offline_blood_oxygenh",
            value: u64::from(self.percent),
        })?;
        Ok(Sample {
            start: self.at,
            end: self.at,
            measurement: Measurement::OxygenSaturation { percent },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDateTime, UnixSeconds};
    use crate::zh_berry::records::{SleepType, StageTotal};
    use crate::zh_common::SleepSession;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn daily_with_steps(hourly_steps: [u16; 24]) -> DailyActivity {
        DailyActivity {
            recorded_at: LocalDateTime {
                year: 2026,
                month: 11,
                day: 29,
                hour: 0,
                minute: 0,
                second: 0,
            },
            step_sum: 0,
            distance_sum: 0,
            calorie_sum: 0,
            hourly_steps,
            hourly_distance: [0; 24],
            hourly_calories: [0; 24],
            steps_frequency: 0,
            distance_frequency: 0,
            calorie_frequency: 0,
            hba: 0,
            today_steps: 0,
            today_calories: 0,
            today_sleep: 0,
            today_walk_calories: 0,
            today_sport_calories: 0,
            hourly_walk_calories: [0; 24],
            hourly_sport_calories: [0; 24],
        }
    }

    #[test]
    fn places_each_hour_with_steps_on_the_local_day() {
        let mut hourly_steps = [0; 24];
        hourly_steps[0] = 100;
        hourly_steps[23] = 250;

        assert_eq!(
            daily_with_steps(hourly_steps).samples(INDIA),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_890_600),
                    end: UnixSeconds(1_795_894_200),
                    measurement: Measurement::StepCount(100),
                },
                Sample {
                    start: UnixSeconds(1_795_973_400),
                    end: UnixSeconds(1_795_977_000),
                    measurement: Measurement::StepCount(250),
                },
            ])
        );
    }

    /// Recorded mid-morning, to show only the record date places the slots.
    const NOVEMBER_29_2026_AT_9: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 9,
        minute: 30,
        second: 0,
    };

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    #[test]
    fn turns_each_hour_with_distance_into_metres() {
        let mut hourly_distance = [0; 24];
        hourly_distance[7] = 850;
        let day = DailyActivity {
            hourly_distance,
            ..daily_with_steps([0; 24])
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![sample(
                1_795_915_800,
                1_795_919_400,
                Measurement::Distance { meters: 850 }
            )])
        );
    }

    #[test]
    fn turns_each_hour_with_energy_into_kilocalories() {
        let mut hourly_calories = [0; 24];
        hourly_calories[23] = 65_535;
        let day = DailyActivity {
            hourly_calories,
            ..daily_with_steps([0; 24])
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![sample(
                1_795_973_400,
                1_795_977_000,
                Measurement::ActiveEnergy {
                    joules: 274_198_440
                }
            )])
        );
    }

    #[test]
    fn lists_steps_before_distance_before_energy() {
        let day = DailyActivity {
            hourly_distance: [1; 24],
            hourly_calories: [1; 24],
            hourly_steps: [1; 24],
            ..daily_with_steps([0; 24])
        };
        let kinds: Vec<_> = day
            .samples(INDIA)
            .unwrap()
            .iter()
            .map(|sample| std::mem::discriminant(&sample.measurement))
            .step_by(24)
            .collect();

        assert_eq!(
            kinds,
            [
                std::mem::discriminant(&Measurement::StepCount(0)),
                std::mem::discriminant(&Measurement::Distance { meters: 0 }),
                std::mem::discriminant(&Measurement::ActiveEnergy { joules: 0 }),
            ]
        );
    }

    fn heart_rate_day_resting_at(resting_bpm: u8) -> HeartRateDay {
        HeartRateDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            bpm: [0; 288],
            max_bpm: 0,
            min_bpm: 0,
            frequency: 5,
            resting_bpm,
            hourly_max_bpm: [0; 24],
            hourly_min_bpm: [0; 24],
        }
    }

    #[test]
    fn spans_the_record_s_local_day_with_the_resting_rate() {
        assert_eq!(
            heart_rate_day_resting_at(58).samples(INDIA),
            Ok(vec![sample(
                1_795_890_600,
                1_795_977_000,
                Measurement::RestingHeartRate { bpm: 58 }
            )])
        );
    }

    #[test]
    fn reads_a_resting_rate_of_zero_or_255_as_none() {
        assert_eq!(
            [0, 255].map(|bpm| heart_rate_day_resting_at(bpm).samples(INDIA)),
            [Ok(Vec::new()), Ok(Vec::new())]
        );
    }

    #[test]
    fn skips_a_stress_score_above_100() {
        let mut values = [0; 144];
        values[0] = 101;
        values[1] = 100;
        let day = StressDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            values,
            max: 0,
            min: 0,
            frequency: 10,
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![sample(
                1_795_891_200,
                1_795_891_800,
                Measurement::Stress { score: 100 }
            )])
        );
    }

    #[test]
    fn turns_each_five_minute_heart_rate_slot_with_a_reading_into_a_sample() {
        let mut bpm = [0; 288];
        bpm[0] = 72;
        bpm[2] = 255;
        bpm[287] = 75;
        let day = HeartRateDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            bpm,
            max_bpm: 0,
            min_bpm: 0,
            frequency: 5,
            resting_bpm: 0,
            hourly_max_bpm: [0; 24],
            hourly_min_bpm: [0; 24],
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![
                sample(
                    1_795_890_600,
                    1_795_890_900,
                    Measurement::HeartRate { bpm: 72 }
                ),
                sample(
                    1_795_976_700,
                    1_795_977_000,
                    Measurement::HeartRate { bpm: 75 }
                ),
            ])
        );
    }

    #[test]
    fn turns_each_ten_minute_spo2_slot_with_a_reading_into_a_sample() {
        let mut percent = [0; 144];
        percent[0] = 97;
        percent[143] = 98;
        let day = Spo2Day {
            recorded_at: NOVEMBER_29_2026_AT_9,
            percent,
            hourly_max_percent: [0; 24],
            hourly_min_percent: [0; 24],
            max_percent: 0,
            min_percent: 0,
            frequency: 10,
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![
                sample(
                    1_795_890_600,
                    1_795_891_200,
                    Measurement::OxygenSaturation { percent: 97 }
                ),
                sample(
                    1_795_976_400,
                    1_795_977_000,
                    Measurement::OxygenSaturation { percent: 98 }
                ),
            ])
        );
    }

    #[test]
    fn turns_each_ten_minute_stress_slot_with_a_score_into_a_sample() {
        let mut values = [0; 144];
        values[5] = 40;
        let day = StressDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            values,
            max: 0,
            min: 0,
            frequency: 10,
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![sample(
                1_795_893_600,
                1_795_894_200,
                Measurement::Stress { score: 40 }
            )])
        );
    }

    #[test]
    fn turns_a_spot_spo2_into_an_instant_sample() {
        let spot = SpotSpo2 {
            at: UnixSeconds(1_795_919_400),
            percent: 97,
        };

        assert_eq!(
            spot.sample(),
            Ok(Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::OxygenSaturation { percent: 97 },
            })
        );
    }

    #[test]
    fn rejects_a_spot_spo2_too_large_for_a_percentage() {
        let spot = SpotSpo2 {
            at: UnixSeconds(1_795_919_400),
            percent: 300,
        };

        assert_eq!(
            spot.sample(),
            Err(Error::ValueOutOfRange {
                field: "history_offline_blood_oxygenh",
                value: 300
            })
        );
    }

    const NO_TOTAL: StageTotal = StageTotal {
        time: 0,
        percent: 0,
    };

    fn sleep_with_breath_rate(average_breath_rate: f32) -> SleepRecord {
        SleepRecord {
            session: SleepSession {
                starts_at: UnixSeconds(1_795_888_800),
                ends_at: UnixSeconds(1_795_914_000),
                stages: Vec::new(),
            },
            duration: 0,
            score: 0,
            awake: NO_TOTAL,
            light: NO_TOTAL,
            deep: NO_TOTAL,
            rem: NO_TOTAL,
            sleep_type: SleepType::Night,
            readiness_score: 0.0,
            average_breath_rate,
        }
    }

    fn breaths_per_minute(rate: f32) -> Option<u8> {
        sleep_with_breath_rate(rate)
            .samples()
            .into_iter()
            .find_map(|sample| match sample.measurement {
                Measurement::RespiratoryRate { breaths_per_minute } => Some(breaths_per_minute),
                _ => None,
            })
    }

    #[test]
    fn spans_the_sleep_session_with_its_breath_rate() {
        assert_eq!(
            sleep_with_breath_rate(14.0).samples(),
            vec![sample(
                1_795_888_800,
                1_795_914_000,
                Measurement::RespiratoryRate {
                    breaths_per_minute: 14
                }
            )]
        );
    }

    #[test]
    fn rounds_a_breath_rate_half_up() {
        assert_eq!(breaths_per_minute(14.5), Some(15));
    }

    #[test]
    fn rounds_a_breath_rate_below_half_down() {
        assert_eq!(breaths_per_minute(14.25), Some(14));
    }

    #[test]
    fn keeps_a_breath_rate_at_the_lower_bound() {
        assert_eq!(breaths_per_minute(4.0), Some(4));
    }

    #[test]
    fn keeps_a_breath_rate_at_the_upper_bound() {
        assert_eq!(breaths_per_minute(60.0), Some(60));
    }

    #[test]
    fn skips_a_breath_rate_below_four() {
        assert_eq!(breaths_per_minute(3.9), None);
    }

    #[test]
    fn skips_a_breath_rate_above_sixty() {
        assert_eq!(breaths_per_minute(60.1), None);
    }

    #[test]
    fn skips_a_breath_rate_that_is_not_a_number() {
        assert_eq!(breaths_per_minute(f32::NAN), None);
    }

    #[test]
    fn skips_an_infinite_breath_rate() {
        assert_eq!(breaths_per_minute(f32::INFINITY), None);
    }
}
