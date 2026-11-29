use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SleepStage};
use crate::time::{LocalDay, MinuteOfDay, UnixSeconds};

const SLEEP_TODAY_COMMAND: u8 = 0x32;
const RECORD_LENGTH: usize = 3;
const HOURS_PER_DAY: u16 = 24;
const MINUTES_PER_DAY: u32 = 24 * 60;

/// A stage that starts at `starts_at` and lasts until the next record's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepRecord {
    pub stage: SleepStage,
    pub starts_at: MinuteOfDay,
}

pub fn sleep_today_request() -> Vec<u8> {
    encode_frame(SLEEP_TODAY_COMMAND, &[]).expect("an empty payload always fits a frame")
}

pub fn decode_sleep_records(payload: &[u8]) -> Result<Vec<SleepRecord>, Error> {
    if !payload.len().is_multiple_of(RECORD_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: RECORD_LENGTH,
        });
    }
    let (records, _) = payload.as_chunks::<RECORD_LENGTH>();
    Ok(records.iter().map(sleep_record).collect())
}

/// The hour is taken modulo 24, as the vendor SDK does.
fn sleep_record([stage, hour, minute]: &[u8; RECORD_LENGTH]) -> SleepRecord {
    let hour = u16::from(*hour) % HOURS_PER_DAY;
    let minute = u16::from(*minute);
    SleepRecord {
        stage: SleepStage::from(*stage),
        starts_at: MinuteOfDay::at(hour, minute),
    }
}

/// Anchors last night's records on `night`, the date of the first record. Each record lasts until the next,
/// crossing midnight when the clock goes back; a final awake record only marks waking, and a final sleeping
/// record lasts until `woke_at`, as the vendor app extends it to the phone clock.
pub fn sleep_samples(
    night: LocalDay,
    records: &[SleepRecord],
    woke_at: UnixSeconds,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let starts = record_instants(night, records)?;
    let ends = starts
        .iter()
        .skip(1)
        .copied()
        .map(Some)
        .chain(std::iter::once(
            records
                .last()
                .filter(|record| record.stage != SleepStage::Awake)
                .map(|_| woke_at),
        ));
    Ok(records
        .iter()
        .zip(starts.iter().copied())
        .zip(ends)
        .filter_map(|((record, start), end)| {
            end.filter(|end| *end > start).map(|end| Sample {
                start,
                end,
                measurement: Measurement::Sleep(record.stage),
            })
        })
        .collect())
}

fn record_instants(
    night: LocalDay,
    records: &[SleepRecord],
) -> Result<Vec<UnixSeconds>, InstantOutOfRange> {
    let mut day_offset = 0;
    let mut previous = None;
    records
        .iter()
        .map(|record| {
            if previous.is_some_and(|previous| record.starts_at < previous) {
                day_offset += MINUTES_PER_DAY;
            }
            previous = Some(record.starts_at);
            night
                .instant(u32::from(record.starts_at.0) + day_offset)
                .ok_or(InstantOutOfRange)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, UtcOffset};

    const NOVEMBER_28_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 28,
        },
        offset: UtcOffset { minutes: 330 },
    };

    fn record(stage: SleepStage, minute: u16) -> SleepRecord {
        SleepRecord {
            stage,
            starts_at: MinuteOfDay(minute),
        }
    }

    #[test]
    fn crosses_midnight_and_drops_the_final_awake_marker() {
        let records = [
            record(SleepStage::Light, 1_390),
            record(SleepStage::Deep, 65),
            record(SleepStage::Awake, 390),
        ];

        assert_eq!(
            sleep_samples(
                NOVEMBER_28_2026_IN_INDIA,
                &records,
                UnixSeconds(1_795_920_000)
            ),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_887_600),
                    end: UnixSeconds(1_795_894_500),
                    measurement: Measurement::Sleep(SleepStage::Light),
                },
                Sample {
                    start: UnixSeconds(1_795_894_500),
                    end: UnixSeconds(1_795_914_000),
                    measurement: Measurement::Sleep(SleepStage::Deep),
                },
            ])
        );
    }

    #[test]
    fn extends_a_final_sleeping_record_to_the_wake_time() {
        let records = [
            record(SleepStage::Light, 1_390),
            record(SleepStage::Deep, 65),
        ];
        let samples = sleep_samples(
            NOVEMBER_28_2026_IN_INDIA,
            &records,
            UnixSeconds(1_795_912_200),
        );

        assert_eq!(
            samples.map(|samples| samples[1].end),
            Ok(UnixSeconds(1_795_912_200))
        );
    }

    #[test]
    fn drops_a_final_record_that_starts_after_the_wake_time() {
        let records = [record(SleepStage::Deep, 65)];

        assert_eq!(
            sleep_samples(
                NOVEMBER_28_2026_IN_INDIA,
                &records,
                UnixSeconds(1_795_800_000)
            ),
            Ok(vec![])
        );
    }

    #[test]
    fn requests_last_nights_sleep_with_command_0x32() {
        assert_eq!(sleep_today_request(), vec![0xFE, 0xEA, 0x10, 0x05, 0x32]);
    }

    #[test]
    fn decodes_each_record_as_a_stage_and_its_start_minute() {
        let records = decode_sleep_records(&[0x01, 23, 10, 0x02, 1, 5]);

        assert_eq!(
            records,
            Ok(vec![
                SleepRecord {
                    stage: SleepStage::Light,
                    starts_at: MinuteOfDay(1_390)
                },
                SleepRecord {
                    stage: SleepStage::Deep,
                    starts_at: MinuteOfDay(65)
                },
            ])
        );
    }

    #[test]
    fn wraps_hour_24_to_midnight() {
        let records = decode_sleep_records(&[0x00, 24, 30]);

        assert_eq!(
            records.map(|records| records[0].starts_at),
            Ok(MinuteOfDay(30))
        );
    }

    #[test]
    fn rejects_a_payload_that_is_not_whole_records() {
        assert_eq!(
            decode_sleep_records(&[0x01, 23]),
            Err(Error::InvalidRecordLength {
                length: 2,
                record_length: 3
            })
        );
    }
}
