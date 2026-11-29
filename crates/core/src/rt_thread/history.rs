use serde_json::Value;

use super::state::SyncCheckpoint;
use super::{
    Error, TimeSeries, TsdbQuery, TsdbRecord, decode_motion, decode_resting_heart_rate,
    decode_sleep, decode_tsdb_count, decode_tsdb_page, heart_rate_samples, motion_samples,
    sleep_samples, spo2_samples, stress_samples, today_heart_rate_request, tsdb_count_request,
    tsdb_query_request,
};
use crate::readings::{InstantOutOfRange, Measurement, Sample, day_long_sample};
use crate::time::{LocalDateTime, LocalDay, UnixSeconds, UtcOffset};

const MIDNIGHT: u32 = 0;
const DAY_BEFORE: u16 = 1;
const FIRST_INDEX: u32 = 0;
const SLEEP_PAGE_SIZE: u32 = 5;
const STRESS_PAGE_SIZE: u32 = 30;
const KEPT_SLEEP_TYPE: i64 = 0;
const EVENT_ID: &str = "00000000-0000-4000-8000-000000000000";

/// Where the history window opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryStart {
    /// The vendor's rule: local midnight of the day before the last finished sync.
    AfterCheckpoint(SyncCheckpoint),
    /// A first sync, for which the facts give no start: local midnight this many days ago.
    DaysAgo(u16),
}

/// Every query covers local midnight of the first day up to now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Window {
    from: UnixSeconds,
    to: UnixSeconds,
    today: LocalDay,
}

impl Window {
    pub(super) fn new(
        start: HistoryStart,
        now: LocalDateTime,
        offset: UtcOffset,
    ) -> Result<Self, InstantOutOfRange> {
        let first_day = match start {
            HistoryStart::AfterCheckpoint(checkpoint) => checkpoint.0.days_before(DAY_BEFORE),
            HistoryStart::DaysAgo(days) => now.date().days_before(days),
        };
        let midnight = LocalDay {
            date: first_day,
            offset,
        };
        Ok(Window {
            from: midnight.instant(MIDNIGHT).ok_or(InstantOutOfRange)?,
            to: now.instant(offset).ok_or(InstantOutOfRange)?,
            today: LocalDay {
                date: now.date(),
                offset,
            },
        })
    }
}

/// The time series the vendor reads after the activity flush, in its order, limited to readings that become samples.
pub(super) struct HistorySync {
    window: Window,
    fetch: Fetch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fetch {
    /// Every record from `index`, asked again from the next index while the watch says its buffer was full.
    AllRecords {
        series: DaySeries,
        index: u32,
    },
    Counting(PagedSeries),
    /// Pages of the series' size until the counted records are read.
    Page {
        series: PagedSeries,
        index: u32,
        count: u64,
    },
    /// The watch's resting heart rate for today, kept in system storage after the series.
    TodaysHeartRate,
}

/// The series read page by page after a count, in the vendor's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PagedSeries {
    Stress,
    Sleep,
}

/// The all-day series read whole, in the vendor's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DaySeries {
    Motion,
    HeartRate,
    Spo2,
}

impl HistorySync {
    pub(super) fn new(window: Window) -> Self {
        HistorySync {
            window,
            fetch: DaySeries::Motion.first_fetch(),
        }
    }

    pub(super) fn query(&self, packet_id: u8) -> Vec<u8> {
        match self.fetch {
            Fetch::AllRecords { series, index } => {
                self.records_query(packet_id, series.file(), index, None)
            }
            Fetch::Counting(series) => {
                tsdb_count_request(packet_id, series.file(), self.window.from, self.window.to)
            }
            Fetch::Page { series, index, .. } => {
                self.records_query(packet_id, series.file(), index, Some(series.page_size()))
            }
            Fetch::TodaysHeartRate => today_heart_rate_request(packet_id),
        }
    }

    /// The reply's samples, and the sync that asks the next query while one is left.
    pub(super) fn take(self, reply: &[u8]) -> Result<(Vec<Sample>, Option<HistorySync>), Error> {
        let (samples, next) = match self.fetch {
            Fetch::AllRecords { series, index } => take_records(series, index, reply)?,
            Fetch::Counting(series) => (Vec::new(), first_page(series, reply)?),
            Fetch::Page {
                series,
                index,
                count,
            } => take_page(series, index, count, reply)?,
            Fetch::TodaysHeartRate => (self.resting_heart_rate_samples(reply)?, None),
        };
        Ok((samples, next.map(|fetch| HistorySync { fetch, ..self })))
    }

    fn resting_heart_rate_samples(&self, reply: &[u8]) -> Result<Vec<Sample>, Error> {
        let Some(bpm) = decode_resting_heart_rate(reply)? else {
            return Ok(Vec::new());
        };
        let measurement = Measurement::RestingHeartRate { bpm };
        let sample = day_long_sample(self.window.today, measurement)
            .map_err(|_| Error::InstantOutOfRange)?;
        Ok(vec![sample])
    }

    fn records_query(
        &self,
        packet_id: u8,
        series: TimeSeries,
        index: u32,
        count: Option<u32>,
    ) -> Vec<u8> {
        let query = TsdbQuery {
            series,
            from: self.window.from,
            to: self.window.to,
            index,
            count,
        };
        tsdb_query_request(packet_id, query, EVENT_ID)
    }
}

impl DaySeries {
    fn first_fetch(self) -> Fetch {
        Fetch::AllRecords {
            series: self,
            index: FIRST_INDEX,
        }
    }

    fn file(self) -> TimeSeries {
        match self {
            DaySeries::Motion => TimeSeries::Motion,
            DaySeries::HeartRate => TimeSeries::HeartRate,
            DaySeries::Spo2 => TimeSeries::Spo2,
        }
    }

    fn samples(self, records: &[TsdbRecord]) -> Result<Vec<Sample>, Error> {
        match self {
            DaySeries::Motion => step_samples(records),
            DaySeries::HeartRate => heart_rate_samples(records),
            DaySeries::Spo2 => spo2_samples(records),
        }
    }

    /// Stress follows the all-day series.
    fn next_fetch(self) -> Fetch {
        match self {
            DaySeries::Motion => DaySeries::HeartRate.first_fetch(),
            DaySeries::HeartRate => DaySeries::Spo2.first_fetch(),
            DaySeries::Spo2 => Fetch::Counting(PagedSeries::Stress),
        }
    }
}

impl PagedSeries {
    fn file(self) -> TimeSeries {
        match self {
            PagedSeries::Stress => TimeSeries::Stress,
            PagedSeries::Sleep => TimeSeries::Sleep,
        }
    }

    fn page_size(self) -> u32 {
        match self {
            PagedSeries::Stress => STRESS_PAGE_SIZE,
            PagedSeries::Sleep => SLEEP_PAGE_SIZE,
        }
    }

    fn samples(self, records: &[TsdbRecord]) -> Result<Vec<Sample>, Error> {
        match self {
            PagedSeries::Stress => stress_samples(records),
            PagedSeries::Sleep => kept_sleep_samples(records),
        }
    }

    /// Sleep follows stress and the resting heart rate ends the sync.
    fn next_fetch(self) -> Option<Fetch> {
        match self {
            PagedSeries::Stress => Some(Fetch::Counting(PagedSeries::Sleep)),
            PagedSeries::Sleep => Some(Fetch::TodaysHeartRate),
        }
    }
}

/// A missing file has no data; a full buffer that brought no records would ask the same page forever.
fn take_records(
    series: DaySeries,
    index: u32,
    reply: &[u8],
) -> Result<(Vec<Sample>, Option<Fetch>), Error> {
    let Some(page) = decode_tsdb_page(reply)? else {
        return Ok((Vec::new(), Some(series.next_fetch())));
    };
    let samples = series.samples(&page.records)?;
    let next_index = u32::try_from(page.records.len())
        .ok()
        .and_then(|read| index.checked_add(read))
        .filter(|next_index| page.has_more && *next_index > index);
    let next = next_index.map_or(series.next_fetch(), |index| Fetch::AllRecords {
        series,
        index,
    });
    Ok((samples, Some(next)))
}

fn step_samples(records: &[TsdbRecord]) -> Result<Vec<Sample>, Error> {
    let mut samples = Vec::new();
    for record in records {
        samples.extend(motion_samples(&decode_motion(record)?));
    }
    Ok(samples)
}

/// No file and no records move on to the next series.
fn first_page(series: PagedSeries, reply: &[u8]) -> Result<Option<Fetch>, Error> {
    let count = decode_tsdb_count(reply)?.unwrap_or_default();
    Ok(page(series, FIRST_INDEX, count).or_else(|| series.next_fetch()))
}

fn page(series: PagedSeries, index: u32, count: u64) -> Option<Fetch> {
    (u64::from(index) < count).then_some(Fetch::Page {
        series,
        index,
        count,
    })
}

fn take_page(
    series: PagedSeries,
    index: u32,
    count: u64,
    reply: &[u8],
) -> Result<(Vec<Sample>, Option<Fetch>), Error> {
    let records = decode_tsdb_page(reply)?
        .map(|page| page.records)
        .unwrap_or_default();
    let next = index
        .checked_add(series.page_size())
        .and_then(|next_index| page(series, next_index, count))
        .or_else(|| series.next_fetch());
    Ok((series.samples(&records)?, next))
}

/// The vendor keeps type 0 sessions only and never reads the others.
fn kept_sleep_samples(records: &[TsdbRecord]) -> Result<Vec<Sample>, Error> {
    let mut samples = Vec::new();
    for record in records.iter().filter(|record| is_kept_sleep(record)) {
        samples.extend(sleep_samples(&decode_sleep(record)?));
    }
    Ok(samples)
}

fn is_kept_sleep(record: &TsdbRecord) -> bool {
    record.value.get("type").and_then(Value::as_i64) == Some(KEPT_SLEEP_TYPE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_thread::{Ubjson, encode_ubjson};
    use crate::time::LocalDate;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const NOVEMBER_27_MIDNIGHT_IN_INDIA: UnixSeconds = UnixSeconds(1_795_717_800);
    const NOW: UnixSeconds = UnixSeconds(1_795_926_600);
    const WINDOW: Window = Window {
        from: NOVEMBER_27_MIDNIGHT_IN_INDIA,
        to: NOW,
        today: LocalDay {
            date: LocalDate {
                year: 2026,
                month: 11,
                day: 29,
            },
            offset: INDIA,
        },
    };

    fn sync(fetch: Fetch) -> HistorySync {
        HistorySync {
            window: WINDOW,
            fetch,
        }
    }

    fn page(records: Vec<Ubjson>, has_more: bool) -> Vec<u8> {
        encode_ubjson(&Ubjson::object(vec![
            ("result", Ubjson::Integer(0)),
            ("buf_is_full", Ubjson::Bool(has_more)),
            ("count", Ubjson::Integer(records.len() as i64)),
            ("records", Ubjson::Array(records)),
        ]))
    }

    fn record(at: i64, value: &str) -> Ubjson {
        Ubjson::object(vec![
            ("ts", Ubjson::Integer(at)),
            ("d", Ubjson::String(value.to_owned())),
        ])
    }

    fn record_count(count: i64) -> Vec<u8> {
        encode_ubjson(&Ubjson::object(vec![
            ("result", Ubjson::Integer(0)),
            ("count", Ubjson::Integer(count)),
        ]))
    }

    fn missing_file() -> Vec<u8> {
        encode_ubjson(&Ubjson::object(vec![("result", Ubjson::Integer(-2))]))
    }

    fn next_fetch(fetch: Fetch, reply: &[u8]) -> Result<Option<Fetch>, Error> {
        sync(fetch)
            .take(reply)
            .map(|(_, next)| next.map(|history| history.fetch))
    }

    fn heart_rate_records(count: usize) -> Vec<Ubjson> {
        vec![record(1_795_924_800, "72"); count]
    }

    #[test]
    fn opens_a_first_sync_window_at_midnight_some_days_ago() {
        assert_eq!(
            Window::new(HistoryStart::DaysAgo(2), NOVEMBER_29_2026_10_AM, INDIA),
            Ok(WINDOW)
        );
    }

    #[test]
    fn asks_again_from_the_next_index_while_the_buffer_was_full() {
        let fetch = DaySeries::HeartRate.first_fetch();

        assert_eq!(
            next_fetch(fetch, &page(heart_rate_records(2), true)),
            Ok(Some(Fetch::AllRecords {
                series: DaySeries::HeartRate,
                index: 2
            }))
        );
    }

    #[test]
    fn reads_heart_rate_after_the_last_motion_page() {
        assert_eq!(
            next_fetch(DaySeries::Motion.first_fetch(), &page(Vec::new(), false)),
            Ok(Some(DaySeries::HeartRate.first_fetch()))
        );
    }

    #[test]
    fn moves_on_when_a_full_buffer_brings_no_records() {
        assert_eq!(
            next_fetch(DaySeries::HeartRate.first_fetch(), &page(Vec::new(), true)),
            Ok(Some(DaySeries::Spo2.first_fetch()))
        );
    }

    #[test]
    fn counts_stress_after_the_last_spo2_page() {
        assert_eq!(
            next_fetch(DaySeries::Spo2.first_fetch(), &page(Vec::new(), false)),
            Ok(Some(Fetch::Counting(PagedSeries::Stress)))
        );
    }

    #[test]
    fn pages_stress_thirty_records_at_a_time() {
        let fetch = Fetch::Counting(PagedSeries::Stress);

        assert_eq!(
            next_fetch(fetch, &record_count(31)),
            Ok(Some(Fetch::Page {
                series: PagedSeries::Stress,
                index: 0,
                count: 31
            }))
        );
    }

    #[test]
    fn asks_the_next_stress_page_from_index_thirty() {
        let fetch = Fetch::Page {
            series: PagedSeries::Stress,
            index: 0,
            count: 31,
        };

        assert_eq!(
            next_fetch(fetch, &page(Vec::new(), false)),
            Ok(Some(Fetch::Page {
                series: PagedSeries::Stress,
                index: 30,
                count: 31
            }))
        );
    }

    #[test]
    fn counts_sleep_after_the_last_stress_page() {
        let fetch = Fetch::Page {
            series: PagedSeries::Stress,
            index: 30,
            count: 31,
        };

        assert_eq!(
            next_fetch(fetch, &page(Vec::new(), false)),
            Ok(Some(Fetch::Counting(PagedSeries::Sleep)))
        );
    }

    #[test]
    fn counts_sleep_when_no_stress_is_counted() {
        assert_eq!(
            next_fetch(Fetch::Counting(PagedSeries::Stress), &record_count(0)),
            Ok(Some(Fetch::Counting(PagedSeries::Sleep)))
        );
    }

    #[test]
    fn counts_sleep_when_the_stress_file_is_missing() {
        assert_eq!(
            next_fetch(Fetch::Counting(PagedSeries::Stress), &missing_file()),
            Ok(Some(Fetch::Counting(PagedSeries::Sleep)))
        );
    }

    #[test]
    fn keeps_the_stress_scores_of_a_page() {
        let records = vec![
            record(1_795_924_800, r#"{"score": 40, "measureType": 1}"#),
            record(1_795_925_700, r#"{"score": 0, "measureType": 1}"#),
        ];
        let page_fetch = Fetch::Page {
            series: PagedSeries::Stress,
            index: 0,
            count: 2,
        };

        assert_eq!(
            sync(page_fetch)
                .take(&page(records, false))
                .map(|(samples, _)| samples.len()),
            Ok(1)
        );
    }

    #[test]
    fn reads_the_resting_rate_when_no_sleep_is_counted() {
        assert_eq!(
            next_fetch(Fetch::Counting(PagedSeries::Sleep), &record_count(0)),
            Ok(Some(Fetch::TodaysHeartRate))
        );
    }

    #[test]
    fn reads_the_resting_rate_when_the_sleep_file_is_missing() {
        assert_eq!(
            next_fetch(Fetch::Counting(PagedSeries::Sleep), &missing_file()),
            Ok(Some(Fetch::TodaysHeartRate))
        );
    }

    #[test]
    fn reads_the_resting_rate_after_the_page_that_reaches_the_count() {
        let fetch = Fetch::Page {
            series: PagedSeries::Sleep,
            index: 5,
            count: 10,
        };

        assert_eq!(
            next_fetch(fetch, &page(Vec::new(), false)),
            Ok(Some(Fetch::TodaysHeartRate))
        );
    }

    #[test]
    fn rejects_a_kept_sleep_session_without_its_start() {
        let records = vec![record(1_795_897_200, r#"{"type": 0}"#)];
        let taken = sync(Fetch::Page {
            series: PagedSeries::Sleep,
            index: 0,
            count: 1,
        })
        .take(&page(records, false));

        assert_eq!(
            taken.err(),
            Some(Error::MissingMember {
                name: "enter_sleep_stamp"
            })
        );
    }

    const TODAYS_RESTING_RATE: &[u8] =
        br#"{"heartrate.hrTodayLimitObject": {"restingHeartRate": 58}}"#;

    #[test]
    fn asks_for_the_storage_key_that_holds_the_resting_rate() {
        assert_eq!(
            sync(Fetch::TodaysHeartRate).query(0x01),
            today_heart_rate_request(0x01)
        );
    }

    #[test]
    fn turns_the_resting_rate_into_a_sample_of_the_whole_day() {
        let (samples, _) = sync(Fetch::TodaysHeartRate)
            .take(TODAYS_RESTING_RATE)
            .expect("a valid reply");

        assert_eq!(
            samples,
            vec![Sample {
                start: UnixSeconds(1_795_890_600),
                end: UnixSeconds(1_795_977_000),
                measurement: Measurement::RestingHeartRate { bpm: 58 },
            }]
        );
    }

    #[test]
    fn ends_after_the_resting_rate() {
        assert_eq!(
            next_fetch(Fetch::TodaysHeartRate, TODAYS_RESTING_RATE),
            Ok(None)
        );
    }

    #[test]
    fn emits_no_sample_for_a_missing_resting_rate() {
        let (samples, _) = sync(Fetch::TodaysHeartRate)
            .take(br#"{"heartrate.hrTodayLimitObject": {"restingHeartRate": 0}}"#)
            .expect("a valid reply");

        assert_eq!(samples, Vec::new());
    }
}
