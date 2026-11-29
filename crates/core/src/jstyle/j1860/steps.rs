use super::history::History;
use super::samples::{minute_samples, minutes_from};
use crate::jstyle::{Error, HistoryBatch, decode_history};
use crate::readings::{InstantOutOfRange, Sample, StepSample};
use crate::time::{LocalDateTime, UtcOffset};

const MINUTES_PER_RECORD: usize = 10;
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

impl StepsRecord {
    /// One step count per minute, anchored on the record's minute.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let readings: Vec<StepSample> = minutes_from(self.starts_at)
            .zip(self.minute_steps)
            .map(|(starts_at, steps)| StepSample {
                starts_at,
                steps: u16::from(steps),
            })
            .collect();
        minute_samples(self.starts_at, offset, &readings)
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
    use crate::readings::Measurement;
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
                10,
                Sample {
                    start: UnixSeconds(1_795_919_820),
                    end: UnixSeconds(1_795_919_880),
                    measurement: Measurement::StepCount(46),
                }
            ))
        );
    }
}
