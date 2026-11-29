use super::history::History;
use super::samples::{minute_samples, minutes_from};
use crate::jstyle::{Error, HistoryBatch, decode_history};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, SlotReading, StepSample, divide_rounding_half_up,
    slot_samples,
};
use crate::time::{LocalDateTime, LocalDay, MinuteOfDay, UtcOffset};

const MINUTES_PER_RECORD: usize = 10;
const RECORD_SLOT_MINUTES: u16 = 10;
const CAL_PER_KILOCALORIE: u32 = 1_000;
const STEPS_VALUES_LENGTH: usize = 16;
const CAL_PER_HUNDREDTH_KCAL: u32 = 10;
const METRES_PER_HUNDREDTH_KM: u32 = 10;

/// Ten minutes of activity from `starts_at` in the watch's local time; `minute_steps[i]` counts minute `i`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepsRecord {
    pub starts_at: LocalDateTime,
    pub steps: u16,
    pub calories_cal: u32,
    pub distance_metres: u32,
    pub minute_steps: [u8; MINUTES_PER_RECORD],
}

/// A total the watch gives for the whole ten minutes of its record.
struct RecordTotal {
    starts_at: MinuteOfDay,
    measurement: Measurement,
}

impl SlotReading for RecordTotal {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        self.measurement
    }
}

impl StepsRecord {
    /// One step count per minute, anchored on the record's minute, then the ten-minute distance and energy.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let mut samples = self.minute_step_samples(offset)?;
        samples.extend(self.total_samples(offset)?);
        Ok(samples)
    }

    fn minute_step_samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let readings: Vec<StepSample> = minutes_from(self.starts_at)
            .zip(self.minute_steps)
            .map(|(starts_at, steps)| StepSample {
                starts_at,
                steps: u16::from(steps),
            })
            .collect();
        minute_samples(self.starts_at, offset, &readings)
    }

    fn total_samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let starts_at = self.starts_at.minute_of_day();
        let totals = [
            Measurement::Distance {
                meters: self.distance_metres,
            },
            Measurement::ActiveEnergy {
                kilocalories: divide_rounding_half_up(self.calories_cal, CAL_PER_KILOCALORIE),
            },
        ]
        .map(|measurement| RecordTotal {
            starts_at,
            measurement,
        });
        let day = LocalDay {
            date: self.starts_at.date(),
            offset,
        };
        slot_samples(day, &totals, RECORD_SLOT_MINUTES)
    }
}

pub fn decode_steps(notification: &[u8]) -> Result<HistoryBatch<StepsRecord>, Error> {
    decode_history(notification, History::Steps as u8, steps_record)
}

/// Calories and distance arrive in hundredths of a kcal and of a km.
fn steps_record(
    starts_at: LocalDateTime,
    values: [u8; STEPS_VALUES_LENGTH],
) -> Result<StepsRecord, Error> {
    let [
        steps_low,
        steps_high,
        calories_low,
        calories_high,
        distance_low,
        distance_high,
        minute_steps @ ..,
    ] = values;
    let hundredths_kcal = u16::from_le_bytes([calories_low, calories_high]);
    let hundredths_km = u16::from_le_bytes([distance_low, distance_high]);
    Ok(StepsRecord {
        starts_at,
        steps: u16::from_le_bytes([steps_low, steps_high]),
        calories_cal: u32::from(hundredths_kcal) * CAL_PER_HUNDREDTH_KCAL,
        distance_metres: u32::from(hundredths_km) * METRES_PER_HUNDREDTH_KM,
        minute_steps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const STEPS_RECORD: [u8; 25] = [
        0x52, 0x01, 0x00, 0x26, 0x11, 0x29, 0x08, 0x00, 0x00, 0x23, 0x01, 0xD2, 0x04, 0xC8, 0x00,
        0x14, 0x19, 0x1E, 0x23, 0x28, 0x2D, 0x32, 0x2E, 0x00, 0x00,
    ];

    #[test]
    fn decodes_totals_and_minute_counts() {
        assert_eq!(
            decode_steps(&STEPS_RECORD).map(|batch| batch.records),
            Ok(vec![StepsRecord {
                starts_at: LocalDateTime {
                    year: 2026,
                    month: 11,
                    day: 29,
                    hour: 8,
                    minute: 0,
                    second: 0,
                },
                steps: 291,
                calories_cal: 12_340,
                distance_metres: 2_000,
                minute_steps: [20, 25, 30, 35, 40, 45, 50, 46, 0, 0],
            }])
        );
    }

    #[test]
    fn spreads_the_minute_counts_one_minute_apart() {
        let record = decode_steps(&STEPS_RECORD).unwrap().records[0];
        let india = UtcOffset { minutes: 330 };

        assert_eq!(
            record
                .samples(india)
                .map(|samples| (samples.len(), samples[7])),
            Ok((
                12,
                Sample {
                    start: UnixSeconds(1_795_919_820),
                    end: UnixSeconds(1_795_919_880),
                    measurement: Measurement::StepCount(46),
                }
            ))
        );
    }

    fn total_samples_of(record: StepsRecord) -> Result<Vec<Sample>, InstantOutOfRange> {
        record
            .samples(UtcOffset { minutes: 330 })
            .map(|samples| samples[MINUTES_PER_RECORD..].to_vec())
    }

    #[test]
    fn spans_the_ten_minutes_with_the_distance_and_energy() {
        let record = decode_steps(&STEPS_RECORD).unwrap().records[0];
        let ten_minutes = |measurement| Sample {
            start: UnixSeconds(1_795_919_400),
            end: UnixSeconds(1_795_920_000),
            measurement,
        };

        assert_eq!(
            total_samples_of(record),
            Ok(vec![
                ten_minutes(Measurement::Distance { meters: 2_000 }),
                ten_minutes(Measurement::ActiveEnergy { kilocalories: 12 }),
            ])
        );
    }

    #[test]
    fn rounds_half_a_kilocalorie_up() {
        let mut record = decode_steps(&STEPS_RECORD).unwrap().records[0];
        record.calories_cal = 12_500;

        assert_eq!(
            total_samples_of(record).map(|samples| samples[1].measurement),
            Ok(Measurement::ActiveEnergy { kilocalories: 13 })
        );
    }
}
