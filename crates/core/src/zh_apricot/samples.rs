use std::ops::{RangeFrom, RangeInclusive};

use super::Error;
use super::records::{DailyActivity, HeartRateDay};
use super::vitals::{ContinuousSpo2Day, RespiratoryRateDay, StressDay, TemperatureDay};
use crate::readings::{Measurement, Sample, joules_from_kilocalories};
use crate::time::UtcOffset;
use crate::zh_common::DaySlots;

/// 0 and 255 mean the slot holds no heart rate.
const HEART_RATE_READINGS: RangeInclusive<u8> = 1..=254;
/// Breaths per minute; 0 means no reading, and the unit is the name's, so only plausible rates pass.
const RESPIRATORY_RATE_READINGS: RangeInclusive<u8> = 4..=60;
const RESPIRATORY_RATE_SLOT_SECONDS: u32 = 300;
const SPO2_READINGS: RangeFrom<u8> = 1..;
const ACTIVITY_COUNTS: RangeFrom<u16> = 1..;
const STRESS_READINGS: RangeFrom<u16> = 1..;
const TEMPERATURE_READINGS: RangeFrom<u16> = 1..;
const HUNDREDTHS_PER_TENTH: u16 = 10;
const HALF_A_TENTH: u16 = 5;
const MINUTES_PER_DAY: u32 = 24 * 60;
const NO_RESTING_RATE: u8 = 0;

impl DailyActivity {
    /// Steps, then distance, then energy, each as one sample per slot that has any.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, Error> {
        Ok([
            self.series_samples(
                offset,
                self.slot_length,
                &self.steps,
                Measurement::StepCount,
            )?,
            self.series_samples(
                offset,
                self.distance_slot_length,
                &self.distance,
                |meters| Measurement::Distance { meters },
            )?,
            self.series_samples(
                offset,
                self.calorie_slot_length,
                &self.calories,
                |kilocalories| Measurement::ActiveEnergy {
                    joules: joules_from_kilocalories(kilocalories),
                },
            )?,
        ]
        .concat())
    }

    /// A series whose record gave no slot length cannot be placed, so it gives no samples.
    fn series_samples(
        &self,
        offset: UtcOffset,
        slot_length: u32,
        counts: &[u16],
        measure: fn(u32) -> Measurement,
    ) -> Result<Vec<Sample>, Error> {
        if slot_length == 0 {
            return Ok(Vec::new());
        }
        let slots = DaySlots::of_minutes(self.recorded_at, offset, slot_length);
        Ok(slots.samples(counts.iter().map(|&count| {
            ACTIVITY_COUNTS
                .contains(&count)
                .then(|| measure(u32::from(count)))
        }))?)
    }
}

impl HeartRateDay {
    /// The resting rate, when the record has one, follows as a sample of the whole record day.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, Error> {
        let slots = DaySlots::of_seconds(self.recorded_at, offset, self.slot_seconds);
        let mut samples = slots.samples(self.bpm.iter().map(|&bpm| {
            HEART_RATE_READINGS
                .contains(&bpm)
                .then_some(Measurement::HeartRate { bpm })
        }))?;
        samples.extend(self.resting_samples(offset)?);
        Ok(samples)
    }

    /// An absent rate reads as 0, as in proto3.
    fn resting_samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, Error> {
        let whole_day = DaySlots::of_minutes(self.recorded_at, offset, MINUTES_PER_DAY);
        let resting =
            (self.resting_bpm != NO_RESTING_RATE).then_some(Measurement::RestingHeartRate {
                bpm: self.resting_bpm,
            });
        Ok(whole_day.samples([resting])?)
    }
}

impl ContinuousSpo2Day {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, Error> {
        let slots = DaySlots::of_minutes(self.recorded_at, offset, self.slot_length);
        Ok(slots.samples(self.percent.iter().map(|&percent| {
            SPO2_READINGS
                .contains(&percent)
                .then_some(Measurement::OxygenSaturation { percent })
        }))?)
    }
}

impl StressDay {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, Error> {
        let readings = self
            .values
            .iter()
            .map(|&value| {
                STRESS_READINGS
                    .contains(&value)
                    .then(|| stress_score(value).map(|score| Measurement::Stress { score }))
                    .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;
        let slots = DaySlots::of_seconds(self.recorded_at, offset, self.slot_seconds);
        Ok(slots.samples(readings)?)
    }
}

impl RespiratoryRateDay {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, Error> {
        let slots = DaySlots::of_seconds(self.recorded_at, offset, RESPIRATORY_RATE_SLOT_SECONDS);
        Ok(
            slots.samples(self.breaths_per_minute.iter().map(|&breaths_per_minute| {
                RESPIRATORY_RATE_READINGS
                    .contains(&breaths_per_minute)
                    .then_some(Measurement::RespiratoryRate { breaths_per_minute })
            }))?,
        )
    }
}

impl TemperatureDay {
    /// Rounded to the tenth of a degree that skin temperature readings carry.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, Error> {
        let slots = DaySlots::of_minutes(self.recorded_at, offset, self.slot_length);
        Ok(
            slots.samples(self.hundredths_celsius.iter().map(|&hundredths| {
                TEMPERATURE_READINGS
                    .contains(&hundredths)
                    .then_some(Measurement::SkinTemperature {
                        deci_celsius: nearest_tenth(hundredths),
                    })
            }))?,
        )
    }
}

fn stress_score(value: u16) -> Result<u8, Error> {
    u8::try_from(value).map_err(|_| Error::ValueOutOfRange {
        field: "pressure_data",
        value: u64::from(value),
    })
}

fn nearest_tenth(hundredths: u16) -> u16 {
    let round_up = hundredths % HUNDREDTHS_PER_TENTH >= HALF_A_TENTH;
    hundredths / HUNDREDTHS_PER_TENTH + u16::from(round_up)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDateTime, UnixSeconds};

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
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

    fn daily_activity() -> DailyActivity {
        DailyActivity {
            recorded_at: NOVEMBER_29_2026_AT_9,
            slot_length: 60,
            steps: vec![100, 0, 250],
            distance_slot_length: 30,
            distance: vec![0, 80],
            calorie_slot_length: 120,
            calories: vec![5, 0],
            total_steps: 350,
        }
    }

    #[test]
    fn turns_each_slot_with_steps_into_a_step_count() {
        assert_eq!(
            daily_activity()
                .samples(INDIA)
                .map(|samples| samples[..2].to_vec()),
            Ok(vec![
                sample(1_795_890_600, 1_795_894_200, Measurement::StepCount(100)),
                sample(1_795_897_800, 1_795_901_400, Measurement::StepCount(250)),
            ])
        );
    }

    #[test]
    fn turns_each_slot_with_metres_into_a_distance_over_the_distance_slot_length() {
        assert_eq!(
            daily_activity().samples(INDIA).map(|samples| samples[2]),
            Ok(sample(
                1_795_892_400,
                1_795_894_200,
                Measurement::Distance { meters: 80 }
            ))
        );
    }

    #[test]
    fn turns_each_slot_with_kilocalories_into_energy_over_the_calorie_slot_length() {
        assert_eq!(
            daily_activity().samples(INDIA).map(|samples| samples[3]),
            Ok(sample(
                1_795_890_600,
                1_795_897_800,
                Measurement::ActiveEnergy { joules: 20_920 }
            ))
        );
    }

    #[test]
    fn gives_no_distance_for_a_record_without_a_distance_slot_length() {
        let day = DailyActivity {
            distance_slot_length: 0,
            ..daily_activity()
        };

        assert_eq!(day.samples(INDIA).map(|samples| samples.len()), Ok(3));
    }

    #[test]
    fn turns_each_heart_rate_slot_with_a_reading_into_a_sample() {
        let day = HeartRateDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            slot_seconds: 300,
            bpm: vec![72, 255, 0, 75],
            resting_bpm: 58,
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
                    1_795_891_500,
                    1_795_891_800,
                    Measurement::HeartRate { bpm: 75 }
                ),
                sample(
                    1_795_890_600,
                    1_795_977_000,
                    Measurement::RestingHeartRate { bpm: 58 }
                ),
            ])
        );
    }

    #[test]
    fn gives_no_resting_rate_when_the_record_has_none() {
        let day = HeartRateDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            slot_seconds: 300,
            bpm: Vec::new(),
            resting_bpm: 0,
        };

        assert_eq!(day.samples(INDIA), Ok(Vec::new()));
    }

    #[test]
    fn turns_each_spo2_slot_with_a_reading_into_a_sample() {
        let day = ContinuousSpo2Day {
            recorded_at: NOVEMBER_29_2026_AT_9,
            slot_length: 10,
            percent: vec![0, 97],
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![sample(
                1_795_891_200,
                1_795_891_800,
                Measurement::OxygenSaturation { percent: 97 }
            )])
        );
    }

    #[test]
    fn turns_each_stress_slot_with_a_score_into_a_sample_of_its_seconds() {
        let day = StressDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            slot_seconds: 30,
            values: vec![0, 40],
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![sample(
                1_795_890_630,
                1_795_890_660,
                Measurement::Stress { score: 40 }
            )])
        );
    }

    #[test]
    fn rejects_a_stress_value_too_large_for_a_score() {
        let day = StressDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            slot_seconds: 30,
            values: vec![256],
        };

        assert_eq!(
            day.samples(INDIA),
            Err(Error::ValueOutOfRange {
                field: "pressure_data",
                value: 256
            })
        );
    }

    #[test]
    fn rounds_each_temperature_slot_to_the_nearest_tenth_of_a_degree() {
        let day = TemperatureDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            slot_length: 30,
            hundredths_celsius: vec![3_424, 0, 3_425],
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![
                sample(
                    1_795_890_600,
                    1_795_892_400,
                    Measurement::SkinTemperature { deci_celsius: 342 }
                ),
                sample(
                    1_795_894_200,
                    1_795_896_000,
                    Measurement::SkinTemperature { deci_celsius: 343 }
                ),
            ])
        );
    }

    fn respiratory_rate_day(breaths_per_minute: Vec<u8>) -> RespiratoryRateDay {
        RespiratoryRateDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            breaths_per_minute,
        }
    }

    fn breaths(start: u32, breaths_per_minute: u8) -> Sample {
        sample(
            start,
            start + 300,
            Measurement::RespiratoryRate { breaths_per_minute },
        )
    }

    #[test]
    fn places_each_respiratory_rate_slot_five_minutes_after_the_last_from_local_midnight() {
        assert_eq!(
            respiratory_rate_day(vec![16, 14]).samples(INDIA),
            Ok(vec![breaths(1_795_890_600, 16), breaths(1_795_890_900, 14)])
        );
    }

    #[test]
    fn skips_a_respiratory_rate_slot_of_zero() {
        assert_eq!(
            respiratory_rate_day(vec![0, 16]).samples(INDIA),
            Ok(vec![breaths(1_795_890_900, 16)])
        );
    }

    #[test]
    fn keeps_only_respiratory_rates_from_4_to_60() {
        let kept = respiratory_rate_day(vec![3, 4, 60, 61])
            .samples(INDIA)
            .map(|samples| samples.into_iter().map(|sample| sample.start).collect());

        assert_eq!(
            kept,
            Ok(vec![UnixSeconds(1_795_890_900), UnixSeconds(1_795_891_200)])
        );
    }

    #[test]
    fn rejects_a_slot_placed_after_2106() {
        let day = HeartRateDay {
            recorded_at: NOVEMBER_29_2026_AT_9,
            slot_seconds: u32::MAX,
            bpm: vec![0, 72],
            resting_bpm: 58,
        };

        assert_eq!(day.samples(INDIA), Err(Error::RecordTimeOutOfRange));
    }
}
