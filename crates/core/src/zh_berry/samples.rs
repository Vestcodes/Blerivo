use std::ops::{RangeFrom, RangeInclusive};

use super::Error;
use super::records::{DailyActivity, HeartRateDay, Spo2Day, SpotSpo2, StressDay};
use crate::readings::{InstantOutOfRange, Measurement, Sample, StepSample, slot_samples};
use crate::time::{LocalDay, MinuteOfDay, UtcOffset};
use crate::zh_common::DaySlots;

const MINUTES_PER_HOUR: u16 = 60;
const NO_STEPS: u16 = 0;
/// 0 and 255 mean the slot holds no heart rate.
const HEART_RATE_READINGS: RangeInclusive<u8> = 1..=254;
/// 0 means the slot holds no reading.
const READINGS: RangeFrom<u8> = 1..;

impl DailyActivity {
    /// One step count per hour of the record's local day; hours without steps are left out.
    pub fn step_samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.recorded_at.date(),
            offset,
        };
        let hours: Vec<StepSample> = (0..)
            .zip(self.hourly_steps)
            .filter(|(_, steps)| *steps != NO_STEPS)
            .map(|(hour, steps)| StepSample {
                starts_at: MinuteOfDay::at(hour, 0),
                steps,
            })
            .collect();
        slot_samples(day, &hours, MINUTES_PER_HOUR)
    }
}

impl HeartRateDay {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let slots = DaySlots::of_minutes(self.recorded_at, offset, u32::from(self.frequency));
        slots.samples(self.bpm.iter().map(|&bpm| {
            HEART_RATE_READINGS
                .contains(&bpm)
                .then_some(Measurement::HeartRate { bpm })
        }))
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
            READINGS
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
            daily_with_steps(hourly_steps).step_samples(INDIA),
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
}
