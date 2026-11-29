use super::records::{
    decode_activity_head, decode_activity_items, decode_heart_rate_head, decode_offset_values,
    decode_series_head,
};
use super::samples::{
    DayRun, activity_samples, heart_rate_samples, resting_heart_rate_sample, stress_samples,
};
use super::{DayHead, Error, Record, RecordKey, SyncChunk, SyncOffset, SyncType};
use crate::readings::Sample;
use crate::session::SessionError;
use crate::time::{LocalDate, LocalDay, UtcOffset};

/// The histories whose items have a documented time base and unit, in sync-type order.
const SYNCED_SERIES: [Series; 3] = [Series::HeartRate, Series::Stress, Series::Activity];
/// The session keeps no offsets between syncs, so every history is read from its start; END_SYNC names the same
/// offset, as the facts do not say how a new one is computed.
const FROM_THE_START: u32 = 0;
/// A day head with this start time replaces the stored day; any other appends to it.
const STARTS_THE_DAY: u32 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Series {
    HeartRate,
    Stress,
    Activity,
}

/// A day head's date and whether its items start at 00:00 or continue the day already running; a heart-rate head
/// also carries the day's resting rate.
#[derive(Debug, Clone, Copy)]
struct Head {
    date: LocalDate,
    starts_day: bool,
    resting_bpm: Option<u8>,
}

/// Reads one history after another, each from START_SYNC until a chunk without more data, then END_SYNC.
pub(super) struct HealthSync {
    offset: UtcOffset,
    series: Series,
    remaining: std::vec::IntoIter<Series>,
    run: Option<DayRun>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Taken {
    Waiting(Vec<Sample>),
    /// The history is read: end it, then start the next one if any is left.
    Ended {
        samples: Vec<Sample>,
        ended: SyncOffset,
        next: Option<SyncOffset>,
    },
}

impl HealthSync {
    /// `None` when the watch supports none of the histories the session reads.
    pub(super) fn for_watch(supported: &[SyncType], offset: UtcOffset) -> Option<Self> {
        let mut series = SYNCED_SERIES
            .into_iter()
            .filter(|series| supported.contains(&series.sync_type()))
            .collect::<Vec<_>>()
            .into_iter();
        let first = series.next()?;
        Some(HealthSync {
            offset,
            series: first,
            remaining: series,
            run: None,
        })
    }

    /// The offset of every history still to read, for the pending-size request.
    pub(super) fn offsets(&self) -> Vec<SyncOffset> {
        std::iter::once(self.series)
            .chain(self.remaining.as_slice().iter().copied())
            .map(Series::start_offset)
            .collect()
    }

    pub(super) fn current(&self) -> SyncOffset {
        self.series.start_offset()
    }

    /// `None` for a chunk of another history.
    pub(super) fn take(&mut self, chunk: &SyncChunk) -> Result<Option<Taken>, SessionError> {
        if chunk.sync_type != self.series.sync_type() {
            return Ok(None);
        }
        let samples = self.read(&chunk.records)?;
        if chunk.has_more {
            return Ok(Some(Taken::Waiting(samples)));
        }
        let ended = self.current();
        let next = self.remaining.next().map(|series| {
            self.series = series;
            self.run = None;
            series.start_offset()
        });
        Ok(Some(Taken::Ended {
            samples,
            ended,
            next,
        }))
    }

    /// Low heart rates have no documented time zone and other keys no documented layout, so they are skipped.
    fn read(&mut self, records: &[Record]) -> Result<Vec<Sample>, SessionError> {
        let mut samples = Vec::new();
        for record in records {
            match record.key {
                RecordKey::Head => {
                    let head = self.series.head(&record.data)?;
                    samples.extend(self.resting_sample(&head)?);
                    self.begin_day(head);
                }
                RecordKey::Items => samples.extend(self.items(&record.data)?),
                RecordKey::LowHeartRate | RecordKey::Other(_) => {}
            }
        }
        Ok(samples)
    }

    fn resting_sample(&self, head: &Head) -> Result<Option<Sample>, SessionError> {
        let day = LocalDay {
            date: head.date,
            offset: self.offset,
        };
        let sample = head
            .resting_bpm
            .and_then(|bpm| resting_heart_rate_sample(day, bpm))
            .transpose()?;
        Ok(sample)
    }

    /// A head that continues its day appends to the day already running; without one the base is unknown, so its
    /// items are skipped.
    fn begin_day(&mut self, head: Head) {
        let day = LocalDay {
            date: head.date,
            offset: self.offset,
        };
        self.run = if head.starts_day {
            Some(DayRun::from_midnight(day))
        } else {
            self.run.filter(|run| run.day == day)
        };
    }

    fn items(&mut self, data: &[u8]) -> Result<Vec<Sample>, SessionError> {
        let series = self.series;
        match &mut self.run {
            Some(run) => series.samples(run, data),
            None => Ok(Vec::new()),
        }
    }
}

impl Series {
    fn sync_type(self) -> SyncType {
        match self {
            Series::HeartRate => SyncType::HeartRate,
            Series::Stress => SyncType::Stress,
            Series::Activity => SyncType::Activity,
        }
    }

    fn start_offset(self) -> SyncOffset {
        SyncOffset {
            sync_type: self.sync_type(),
            data_offset: FROM_THE_START,
        }
    }

    /// A heart-rate or stress head starts its day when its start time is zero; activity items always count from 00:00.
    fn head(self, data: &[u8]) -> Result<Head, Error> {
        match self {
            Series::HeartRate => {
                let head = decode_heart_rate_head(data)?;
                Ok(Head::of(head.day, Some(head.resting_bpm)))
            }
            Series::Stress => Ok(Head::of(decode_series_head(data)?.day, None)),
            Series::Activity => Ok(Head {
                date: decode_activity_head(data)?.date,
                starts_day: true,
                resting_bpm: None,
            }),
        }
    }

    fn samples(self, run: &mut DayRun, data: &[u8]) -> Result<Vec<Sample>, SessionError> {
        let samples = match self {
            Series::HeartRate => heart_rate_samples(run, &decode_offset_values(data)?)?,
            Series::Stress => stress_samples(run, &decode_offset_values(data)?)?,
            Series::Activity => activity_samples(run, &decode_activity_items(data)?)?,
        };
        Ok(samples)
    }
}

impl Head {
    fn of(day: DayHead, resting_bpm: Option<u8>) -> Self {
        Head {
            date: day.date,
            starts_day: day.start_time == STARTS_THE_DAY,
            resting_bpm,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29: [u8; 4] = [0xEA, 0x07, 0x0B, 0x1D];
    const NOVEMBER_28: [u8; 4] = [0xEA, 0x07, 0x0B, 0x1C];
    const START_TIME_ZERO: [u8; 4] = [0x00, 0x00, 0x00, 0x00];
    const START_TIME_120: [u8; 4] = [0x78, 0x00, 0x00, 0x00];

    fn heart_rate_head(date: [u8; 4], start_time: [u8; 4]) -> Record {
        let mut data = [date, start_time].concat();
        data.resize(30, 0);
        Record {
            key: RecordKey::Head,
            index: 0,
            data,
        }
    }

    fn chunk(records: Vec<Record>) -> SyncChunk {
        SyncChunk {
            sync_type: SyncType::HeartRate,
            data_offset: 0,
            data_size: 0,
            has_more: true,
            records,
        }
    }

    fn items(data: &[u8]) -> Record {
        Record {
            key: RecordKey::Items,
            index: 0,
            data: data.to_vec(),
        }
    }

    fn heart_rate_sync() -> Option<HealthSync> {
        HealthSync::for_watch(&[SyncType::HeartRate], INDIA)
    }

    fn after_first_day(second: SyncChunk) -> Option<Taken> {
        let mut sync = heart_rate_sync()?;
        let first = chunk(vec![
            heart_rate_head(NOVEMBER_29, START_TIME_ZERO),
            items(&[30, 70]),
        ]);
        sync.take(&first).ok()?;
        sync.take(&second).ok()?
    }

    #[test]
    fn emits_the_resting_rate_of_a_heart_rate_head_over_its_day() {
        let mut head = heart_rate_head(NOVEMBER_29, START_TIME_ZERO);
        head.data[8] = 58;
        let mut sync = heart_rate_sync().unwrap();

        assert_eq!(
            sync.take(&chunk(vec![head])).ok().flatten(),
            Some(Taken::Waiting(vec![Sample {
                start: UnixSeconds(1_795_890_600),
                end: UnixSeconds(1_795_977_000),
                measurement: Measurement::RestingHeartRate { bpm: 58 }
            }]))
        );
    }

    #[test]
    fn continues_the_running_day_after_a_head_that_appends_to_it() {
        let appended = chunk(vec![
            heart_rate_head(NOVEMBER_29, START_TIME_120),
            items(&[60, 72]),
        ]);

        assert_eq!(
            after_first_day(appended),
            Some(Taken::Waiting(vec![Sample {
                start: UnixSeconds(1_795_890_690),
                end: UnixSeconds(1_795_890_690),
                measurement: Measurement::HeartRate { bpm: 72 }
            }]))
        );
    }

    #[test]
    fn skips_the_items_of_a_head_that_appends_to_a_day_not_running() {
        let appended = chunk(vec![
            heart_rate_head(NOVEMBER_28, START_TIME_120),
            items(&[60, 72]),
        ]);

        assert_eq!(after_first_day(appended), Some(Taken::Waiting(Vec::new())));
    }
}
