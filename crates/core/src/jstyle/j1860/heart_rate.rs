use super::history::History;
use super::samples::{minute_samples, minutes_from};
use crate::jstyle::{Error, HistoryBatch, decode_history};
use crate::readings::instant_sample;
use crate::readings::{HeartRateSample, InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDateTime, UtcOffset};

const MINUTES_PER_BLOCK: usize = 15;

/// One heart rate per minute from `starts_at`; the vendor app reads these only for workouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MinuteHeartRateRecord {
    pub starts_at: LocalDateTime,
    pub bpm: [u8; MINUTES_PER_BLOCK],
}

impl MinuteHeartRateRecord {
    /// One heart rate per minute, anchored on the record's minute; zero readings are kept as sent.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let readings: Vec<HeartRateSample> = minutes_from(self.starts_at)
            .zip(self.bpm)
            .map(|(starts_at, bpm)| HeartRateSample { starts_at, bpm })
            .collect();
        minute_samples(self.starts_at, offset, &readings)
    }
}

/// One stored heart-rate reading, the vendor app's heart-rate history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotHeartRateRecord {
    pub at: LocalDateTime,
    pub bpm: u8,
}

impl SpotHeartRateRecord {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        instant_sample(self.at, offset, Measurement::HeartRate { bpm: self.bpm })
    }
}

pub fn decode_minute_heart_rate(
    notification: &[u8],
) -> Result<HistoryBatch<MinuteHeartRateRecord>, Error> {
    decode_history(
        notification,
        History::MinuteHeartRate as u8,
        |starts_at, bpm| Ok(MinuteHeartRateRecord { starts_at, bpm }),
    )
}

pub fn decode_spot_heart_rate(
    notification: &[u8],
) -> Result<HistoryBatch<SpotHeartRateRecord>, Error> {
    decode_history(notification, History::SpotHeartRate as u8, |at, [bpm]| {
        Ok(SpotHeartRateRecord { at, bpm })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn at(hour: u8, minute: u8, second: u8) -> LocalDateTime {
        LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour,
            minute,
            second,
        }
    }

    #[test]
    fn decodes_fifteen_minutes_of_heart_rate() {
        let block = [
            0x54, 0x03, 0x00, 0x26, 0x11, 0x29, 0x07, 0x00, 0x00, 0x3C, 0x3D, 0x3E, 0x3F, 0x40,
            0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A,
        ];

        assert_eq!(
            decode_minute_heart_rate(&block).map(|batch| batch.records),
            Ok(vec![MinuteHeartRateRecord {
                starts_at: at(7, 0, 0),
                bpm: [60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74],
            }])
        );
    }

    #[test]
    fn anchors_each_heart_rate_on_its_minute() {
        let record = MinuteHeartRateRecord {
            starts_at: at(7, 0, 0),
            bpm: [60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74],
        };

        assert_eq!(
            record
                .samples(INDIA)
                .map(|samples| (samples.len(), samples[14])),
            Ok((
                15,
                Sample {
                    start: UnixSeconds(1_795_916_640),
                    end: UnixSeconds(1_795_916_700),
                    measurement: Measurement::HeartRate { bpm: 74 },
                }
            ))
        );
    }

    #[test]
    fn turns_a_spot_heart_rate_into_an_instant_sample() {
        let record = SpotHeartRateRecord {
            at: at(8, 15, 30),
            bpm: 72,
        };

        assert_eq!(
            record.sample(INDIA),
            Ok(Sample {
                start: UnixSeconds(1_795_920_330),
                end: UnixSeconds(1_795_920_330),
                measurement: Measurement::HeartRate { bpm: 72 },
            })
        );
    }

    #[test]
    fn rejects_a_reading_before_1970() {
        let record = SpotHeartRateRecord {
            at: LocalDateTime {
                year: 1969,
                ..at(8, 15, 30)
            },
            bpm: 72,
        };

        assert_eq!(record.sample(INDIA), Err(InstantOutOfRange));
    }

    #[test]
    fn decodes_a_spot_heart_rate() {
        let record = [0x55, 0x04, 0x00, 0x26, 0x11, 0x29, 0x08, 0x15, 0x30, 0x48];

        assert_eq!(
            decode_spot_heart_rate(&record).map(|batch| batch.records),
            Ok(vec![SpotHeartRateRecord {
                at: at(8, 15, 30),
                bpm: 72,
            }])
        );
    }
}
