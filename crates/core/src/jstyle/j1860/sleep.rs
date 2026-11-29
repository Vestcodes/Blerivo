use super::history::History;
use crate::jstyle::{Error, HistoryBatch, decode_history};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SleepStage};
use crate::time::{LocalDateTime, UnixSeconds, UtcOffset};

const SLEEP_VALUES_LENGTH: usize = 25;
const AWAKE_OR_NO_DATA: u8 = 0xFF;
const SECONDS_PER_VALUE: u32 = 5 * 60;

/// The highest quality value of each stage in the vendor's REM sleep table.
const STAGE_CEILINGS: [(u8, SleepStage); 4] = [
    (14, SleepStage::Deep),
    (44, SleepStage::Light),
    (104, SleepStage::Rem),
    (200, SleepStage::Awake),
];

/// Movement values, one per 5 minutes from `starts_at` in the watch's local time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepRecord {
    pub starts_at: LocalDateTime,
    pub quality: Vec<u8>,
}

impl SleepRecord {
    /// Values 201 to 254 fall outside the vendor's table and stay unknown; FF counts as awake.
    pub fn stages(&self) -> Vec<SleepStage> {
        self.quality.iter().map(|&quality| stage(quality)).collect()
    }

    /// Each stage covers its 5 minutes.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let first = self.starts_at.instant(offset).ok_or(InstantOutOfRange)?;
        Ok((0..)
            .zip(self.stages())
            .map(|(index, stage)| {
                let start = first.0 + index * SECONDS_PER_VALUE;
                Sample {
                    start: UnixSeconds(start),
                    end: UnixSeconds(start + SECONDS_PER_VALUE),
                    measurement: Measurement::Sleep(stage),
                }
            })
            .collect())
    }
}

fn stage(quality: u8) -> SleepStage {
    if quality == AWAKE_OR_NO_DATA {
        return SleepStage::Awake;
    }
    STAGE_CEILINGS
        .iter()
        .find(|(ceiling, _)| quality <= *ceiling)
        .map_or(SleepStage::Unknown(quality), |&(_, stage)| stage)
}

pub fn decode_sleep(notification: &[u8]) -> Result<HistoryBatch<SleepRecord>, Error> {
    decode_history(notification, History::Sleep as u8, sleep_record)
}

/// Byte 0 counts the values in use among the 24 that follow.
fn sleep_record(
    starts_at: LocalDateTime,
    values: [u8; SLEEP_VALUES_LENGTH],
) -> Result<SleepRecord, Error> {
    let [count, quality @ ..] = values;
    let used = quality
        .get(..usize::from(count))
        .ok_or(Error::SleepSampleCountOutOfRange { count })?;
    Ok(SleepRecord {
        starts_at,
        quality: used.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ELEVEN_PM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 23,
        minute: 0,
        second: 0,
    };

    fn record_with_count(count: u8) -> Vec<u8> {
        let mut record = vec![0x53, 0x02, 0x00, 0x26, 0x11, 0x29, 0x23, 0x00, 0x00, count];
        record.extend_from_slice(&[0x0A, 0x20, 0x70]);
        record.resize(34, AWAKE_OR_NO_DATA);
        record
    }

    fn stages(quality: &[u8]) -> Vec<SleepStage> {
        SleepRecord {
            starts_at: ELEVEN_PM,
            quality: quality.to_vec(),
        }
        .stages()
    }

    #[test]
    fn keeps_only_the_counted_quality_values() {
        assert_eq!(
            decode_sleep(&record_with_count(3)).map(|batch| batch.records),
            Ok(vec![SleepRecord {
                starts_at: ELEVEN_PM,
                quality: vec![10, 32, 112],
            }])
        );
    }

    #[test]
    fn rejects_a_count_above_the_24_values() {
        assert_eq!(
            decode_sleep(&record_with_count(25)),
            Err(Error::SleepSampleCountOutOfRange { count: 25 })
        );
    }

    #[test]
    fn maps_each_band_edge_of_the_rem_table() {
        assert_eq!(
            stages(&[0, 14, 15, 44, 45, 104, 105, 200]),
            vec![
                SleepStage::Deep,
                SleepStage::Deep,
                SleepStage::Light,
                SleepStage::Light,
                SleepStage::Rem,
                SleepStage::Rem,
                SleepStage::Awake,
                SleepStage::Awake
            ]
        );
    }

    #[test]
    fn keeps_values_above_the_table_unknown() {
        assert_eq!(stages(&[201]), vec![SleepStage::Unknown(201)]);
    }

    #[test]
    fn counts_ff_as_awake() {
        assert_eq!(stages(&[0xFF]), vec![SleepStage::Awake]);
    }

    #[test]
    fn gives_each_stage_its_5_minutes() {
        let record = SleepRecord {
            starts_at: ELEVEN_PM,
            quality: vec![10, 32],
        };
        let sleep = |start, end, stage| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        };

        assert_eq!(
            record.samples(UtcOffset { minutes: 330 }),
            Ok(vec![
                sleep(1_795_973_400, 1_795_973_700, SleepStage::Deep),
                sleep(1_795_973_700, 1_795_974_000, SleepStage::Light),
            ])
        );
    }

    #[test]
    fn rejects_a_record_before_1970() {
        let record = SleepRecord {
            starts_at: LocalDateTime {
                year: 1969,
                ..ELEVEN_PM
            },
            quality: vec![10],
        };

        assert_eq!(
            record.samples(UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }
}
