use super::records::{
    decode_activity_head, decode_activity_items, decode_body_temperature_head,
    decode_body_temperature_items, decode_heart_rate_head, decode_hrv_head, decode_offset_values,
    decode_series_head, decode_sleep_head, decode_sleep_items, decode_spo2_head,
    decode_spo2_pulse_items,
};
use super::samples::{
    DayRun, NightRun, activity_samples, body_temperature_samples, heart_rate_samples,
    heart_rate_variability_samples, respiratory_rate_samples, resting_heart_rate_sample,
    sleep_samples, spo2_samples, stress_samples,
};
use super::{
    DayHead, Error, OffsetValue, Record, RecordKey, Spo2ItemForm, SyncChunk, SyncOffset, SyncType,
};
use crate::readings::{InstantOutOfRange, Sample};
use crate::session::SessionError;
use crate::time::{LocalDate, LocalDay, UtcOffset};

/// The histories whose items have a documented time base and unit, in sync-type order.
const SYNCED_SERIES: [Series; 8] = [
    Series::Days(DaySeries::HeartRate),
    Series::Days(DaySeries::Stress),
    Series::Days(DaySeries::Spo2),
    Series::Night,
    Series::Days(DaySeries::Activity),
    Series::Days(DaySeries::Hrv),
    Series::Days(DaySeries::RespiratoryRate),
    Series::Days(DaySeries::BodyTemperature),
];
/// The session keeps no offsets between syncs, so every history is read from its start; END_SYNC names the same
/// offset, as the facts do not say how a new one is computed.
const FROM_THE_START: u32 = 0;
/// A day head with this start time replaces the stored day; any other appends to it.
const STARTS_THE_DAY: u32 = 0;

/// A history is a run of days whose items count from a day head, or the nights of the sleep history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Series {
    Days(DaySeries),
    Night,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DaySeries {
    HeartRate,
    Stress,
    Spo2,
    Activity,
    Hrv,
    RespiratoryRate,
    BodyTemperature,
}

/// A day head's date and whether its items start at 00:00 or continue the day already running; a heart-rate head
/// also carries the day's resting rate.
#[derive(Debug, Clone, Copy)]
struct Head {
    date: LocalDate,
    starts_day: bool,
    resting_bpm: Option<u8>,
    spo2_item_form: Spo2ItemForm,
}

/// Reads one history after another, each from START_SYNC until a chunk without more data, then END_SYNC.
pub(super) struct HealthSync {
    offset: UtcOffset,
    series: Series,
    remaining: std::vec::IntoIter<Series>,
    run: Option<DayRun>,
    night: Option<NightRun>,
    spo2_item_form: Spo2ItemForm,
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
            night: None,
            spo2_item_form: Spo2ItemForm::Plain,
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
            self.night = None;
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
                RecordKey::Head if self.series == Series::Night => {
                    self.begin_night(&record.data)?
                }
                RecordKey::Head => {
                    if let Series::Days(days) = self.series {
                        let head = days.head(&record.data)?;
                        samples.extend(self.resting_sample(&head)?);
                        self.begin_day(head);
                    }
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

    /// The night's items follow its fall-asleep time, a wall clock that is read in the phone's zone.
    fn begin_night(&mut self, data: &[u8]) -> Result<(), SessionError> {
        let fall_asleep = decode_sleep_head(data)?.fall_asleep_time;
        let start = fall_asleep.instant(self.offset).ok_or(InstantOutOfRange)?;
        self.night = Some(NightRun::starting_at(start));
        Ok(())
    }

    /// A head that continues its day appends to the day already running; without one the base is unknown, so its
    /// items are skipped.
    fn begin_day(&mut self, head: Head) {
        let day = LocalDay {
            date: head.date,
            offset: self.offset,
        };
        self.spo2_item_form = head.spo2_item_form;
        self.run = if head.starts_day {
            Some(DayRun::from_midnight(day))
        } else {
            self.run.filter(|run| run.day == day)
        };
    }

    fn items(&mut self, data: &[u8]) -> Result<Vec<Sample>, SessionError> {
        match self.series {
            Series::Days(days) => self.day_items(days, data),
            Series::Night => self.night_items(data),
        }
    }

    fn day_items(&mut self, days: DaySeries, data: &[u8]) -> Result<Vec<Sample>, SessionError> {
        let spo2_item_form = self.spo2_item_form;
        match &mut self.run {
            Some(run) => days.samples(run, spo2_item_form, data),
            None => Ok(Vec::new()),
        }
    }

    /// Items of a night whose head has not been seen have no start, so they are skipped.
    fn night_items(&mut self, data: &[u8]) -> Result<Vec<Sample>, SessionError> {
        match &mut self.night {
            Some(night) => Ok(sleep_samples(night, &decode_sleep_items(data)?)?),
            None => Ok(Vec::new()),
        }
    }
}

impl Series {
    fn sync_type(self) -> SyncType {
        match self {
            Series::Days(days) => days.sync_type(),
            Series::Night => SyncType::Sleep,
        }
    }

    fn start_offset(self) -> SyncOffset {
        SyncOffset {
            sync_type: self.sync_type(),
            data_offset: FROM_THE_START,
        }
    }
}

impl DaySeries {
    fn sync_type(self) -> SyncType {
        match self {
            DaySeries::HeartRate => SyncType::HeartRate,
            DaySeries::Stress => SyncType::Stress,
            DaySeries::Spo2 => SyncType::Spo2,
            DaySeries::Activity => SyncType::Activity,
            DaySeries::Hrv => SyncType::Hrv,
            DaySeries::RespiratoryRate => SyncType::RespiratoryRate,
            DaySeries::BodyTemperature => SyncType::BodyTemperature,
        }
    }

    /// Every head but the activity one starts its day when its start time is zero; activity items always count from 00:00.
    fn head(self, data: &[u8]) -> Result<Head, Error> {
        match self {
            DaySeries::HeartRate => {
                let head = decode_heart_rate_head(data)?;
                Ok(Head::of(head.day, Some(head.resting_bpm)))
            }
            DaySeries::Stress => Ok(Head::of(decode_series_head(data)?.day, None)),
            DaySeries::Spo2 => {
                let head = decode_spo2_head(data)?;
                Ok(Head {
                    spo2_item_form: head.item_form(),
                    ..Head::of(head.day, None)
                })
            }
            DaySeries::Hrv => Ok(Head::of(decode_hrv_head(data)?.day, None)),
            DaySeries::RespiratoryRate => Ok(Head::of(decode_series_head(data)?.day, None)),
            DaySeries::BodyTemperature => Ok(Head::of(decode_body_temperature_head(data)?, None)),
            DaySeries::Activity => Ok(Head {
                date: decode_activity_head(data)?.date,
                starts_day: true,
                resting_bpm: None,
                spo2_item_form: Spo2ItemForm::Plain,
            }),
        }
    }

    fn samples(
        self,
        run: &mut DayRun,
        spo2_item_form: Spo2ItemForm,
        data: &[u8],
    ) -> Result<Vec<Sample>, SessionError> {
        let samples = match self {
            DaySeries::HeartRate => heart_rate_samples(run, &decode_offset_values(data)?)?,
            DaySeries::Stress => stress_samples(run, &decode_offset_values(data)?)?,
            DaySeries::Spo2 => spo2_samples(run, &spo2_offset_values(spo2_item_form, data)?)?,
            DaySeries::Activity => activity_samples(run, &decode_activity_items(data)?)?,
            DaySeries::Hrv => heart_rate_variability_samples(run, &decode_offset_values(data)?)?,
            DaySeries::RespiratoryRate => {
                respiratory_rate_samples(run, &decode_offset_values(data)?)?
            }
            DaySeries::BodyTemperature => {
                body_temperature_samples(run, &whole_items(decode_body_temperature_items(data))?)?
            }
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
            spo2_item_form: Spo2ItemForm::Plain,
        }
    }
}

/// A record whose length is no multiple of the head's item size holds no readings.
fn whole_items<Item>(items: Result<Vec<Item>, Error>) -> Result<Vec<Item>, Error> {
    match items {
        Err(Error::InvalidItemLength { .. }) => Ok(Vec::new()),
        other => other,
    }
}

fn spo2_offset_values(form: Spo2ItemForm, data: &[u8]) -> Result<Vec<OffsetValue>, Error> {
    let values = match form {
        Spo2ItemForm::WithPulse => decode_spo2_pulse_items(data).map(|items| {
            items
                .into_iter()
                .map(|item| OffsetValue {
                    offset: item.offset,
                    value: item.percent,
                })
                .collect()
        }),
        Spo2ItemForm::Plain => decode_offset_values(data),
    };
    whole_items(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::{Measurement, SleepStage};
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

    fn typed_chunk(sync_type: SyncType, records: Vec<Record>) -> SyncChunk {
        SyncChunk {
            sync_type,
            ..chunk(records)
        }
    }

    fn spo2_head(item_version: u8) -> Record {
        let mut data = [NOVEMBER_29, START_TIME_ZERO].concat();
        data.resize(14, 0);
        data[13] = item_version;
        Record {
            key: RecordKey::Head,
            index: 0,
            data,
        }
    }

    fn spo2_samples_of(item_version: u8, item_bytes: &[u8]) -> Option<Taken> {
        let mut sync = HealthSync::for_watch(&[SyncType::Spo2], INDIA)?;
        let records = vec![spo2_head(item_version), items(item_bytes)];
        sync.take(&typed_chunk(SyncType::Spo2, records)).ok()?
    }

    fn saturation(seconds: u32, percent: u8) -> Sample {
        Sample {
            start: UnixSeconds(seconds),
            end: UnixSeconds(seconds),
            measurement: Measurement::OxygenSaturation { percent },
        }
    }

    #[test]
    fn reads_three_byte_spo2_items_when_the_head_says_version_2() {
        assert_eq!(
            spo2_samples_of(2, &[30, 97, 68]),
            Some(Taken::Waiting(vec![saturation(1_795_892_400, 97)]))
        );
    }

    #[test]
    fn reads_two_byte_spo2_items_when_the_head_says_any_other_version() {
        assert_eq!(
            spo2_samples_of(1, &[30, 97]),
            Some(Taken::Waiting(vec![saturation(1_795_892_400, 97)]))
        );
    }

    #[test]
    fn skips_a_spo2_record_whose_length_is_no_multiple_of_the_item_size() {
        assert_eq!(
            spo2_samples_of(2, &[30, 97, 68, 60]),
            Some(Taken::Waiting(Vec::new()))
        );
    }

    fn sleep_head() -> Record {
        let mut data = vec![0xEA, 0x07, 0x0B, 0x1C, 23, 10, 30];
        data.resize(29, 0);
        Record {
            key: RecordKey::Head,
            index: 0,
            data,
        }
    }

    fn sleep_sync() -> Option<HealthSync> {
        HealthSync::for_watch(&[SyncType::Sleep], INDIA)
    }

    fn sleeping(start: u32, end: u32, stage: SleepStage) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        }
    }

    #[test]
    fn continues_a_night_into_the_next_chunk() {
        let mut sync = sleep_sync().unwrap();
        let _ = sync.take(&typed_chunk(
            SyncType::Sleep,
            vec![sleep_head(), items(&[2, 90])],
        ));

        assert_eq!(
            sync.take(&typed_chunk(SyncType::Sleep, vec![items(&[3, 60])]))
                .ok()
                .flatten(),
            Some(Taken::Waiting(vec![sleeping(
                1_795_893_030,
                1_795_896_630,
                SleepStage::Deep
            )]))
        );
    }

    #[test]
    fn skips_sleep_items_whose_night_has_no_head() {
        let mut sync = sleep_sync().unwrap();

        assert_eq!(
            sync.take(&typed_chunk(SyncType::Sleep, vec![items(&[2, 90])]))
                .ok()
                .flatten(),
            Some(Taken::Waiting(Vec::new()))
        );
    }

    #[test]
    fn starts_each_night_at_its_own_fall_asleep_time() {
        let mut second_night = sleep_head();
        second_night.data[3] = 0x1D;
        let mut sync = sleep_sync().unwrap();
        let records = vec![sleep_head(), items(&[2, 90]), second_night, items(&[3, 60])];

        assert_eq!(
            sync.take(&typed_chunk(SyncType::Sleep, records))
                .ok()
                .flatten()
                .map(|taken| matches!(taken, Taken::Waiting(samples) if samples[1].start == UnixSeconds(1_795_974_030))),
            Some(true)
        );
    }

    fn day_sync(sync_type: SyncType) -> Option<HealthSync> {
        HealthSync::for_watch(&[sync_type], INDIA)
    }

    fn head_of_length(length: usize) -> Record {
        let mut data = [NOVEMBER_29, START_TIME_ZERO].concat();
        data.resize(length, 0);
        Record {
            key: RecordKey::Head,
            index: 0,
            data,
        }
    }

    fn samples_of(sync_type: SyncType, head: Record, item_bytes: &[u8]) -> Option<Taken> {
        let records = vec![head, items(item_bytes)];
        day_sync(sync_type)?
            .take(&typed_chunk(sync_type, records))
            .ok()?
    }

    #[test]
    fn reads_hrv_in_minutes_when_the_watch_supports_it() {
        assert_eq!(
            samples_of(SyncType::Hrv, head_of_length(14), &[30, 45]),
            Some(Taken::Waiting(vec![Sample {
                start: UnixSeconds(1_795_892_400),
                end: UnixSeconds(1_795_892_400),
                measurement: Measurement::HeartRateVariability { milliseconds: 45 }
            }]))
        );
    }

    #[test]
    fn reads_respiratory_rate_in_minutes_when_the_watch_supports_it() {
        assert_eq!(
            samples_of(SyncType::RespiratoryRate, head_of_length(12), &[20, 16]),
            Some(Taken::Waiting(vec![Sample {
                start: UnixSeconds(1_795_891_800),
                end: UnixSeconds(1_795_891_800),
                measurement: Measurement::RespiratoryRate {
                    breaths_per_minute: 16
                }
            }]))
        );
    }

    #[test]
    fn reads_body_temperature_in_five_byte_items_when_the_watch_supports_it() {
        assert_eq!(
            samples_of(
                SyncType::BodyTemperature,
                head_of_length(17),
                &[30, 0x10, 0x11, 0x54, 0x0D]
            ),
            Some(Taken::Waiting(vec![Sample {
                start: UnixSeconds(1_795_892_400),
                end: UnixSeconds(1_795_892_400),
                measurement: Measurement::SkinTemperature { deci_celsius: 341 }
            }]))
        );
    }

    #[test]
    fn skips_a_body_temperature_record_whose_length_is_no_multiple_of_five() {
        assert_eq!(
            samples_of(
                SyncType::BodyTemperature,
                head_of_length(17),
                &[30, 0x10, 0x11, 0x54]
            ),
            Some(Taken::Waiting(Vec::new()))
        );
    }

    #[test]
    fn reads_the_new_histories_in_sync_type_order_whatever_the_watch_lists_first() {
        let sync = HealthSync::for_watch(
            &[
                SyncType::BodyTemperature,
                SyncType::RespiratoryRate,
                SyncType::Hrv,
                SyncType::Activity,
            ],
            INDIA,
        );

        assert_eq!(
            sync.map(|sync| sync
                .offsets()
                .iter()
                .map(|at| at.sync_type)
                .collect::<Vec<_>>()),
            Some(vec![
                SyncType::Activity,
                SyncType::Hrv,
                SyncType::RespiratoryRate,
                SyncType::BodyTemperature
            ])
        );
    }
}
