use super::Error;
use super::records::{DailyActivity, SpotSpo2};
use crate::readings::{InstantOutOfRange, Measurement, Sample, StepSample, slot_samples};
use crate::time::{LocalDay, MinuteOfDay, UtcOffset};

const MINUTES_PER_HOUR: u16 = 60;
const NO_STEPS: u16 = 0;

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
