use std::collections::VecDeque;

use super::link::{Outgoing, Reply};
use super::{
    Features, HistoryReceiver, HistoryTransfer, LocalSeconds, Payload, StepFrame,
    decode_heart_rate_history, decode_periodic_history, decode_sleep, decode_spo2_history,
    decode_step_frame, decode_temperature_series, heart_rate_history_request, hrv_history_request,
    sleep_request, spo2_history_request, step_samples, steps_request, stress_history_request,
    temperature_series_request,
};
use crate::readings::{InstantOutOfRange, Sample};
use crate::session::{SessionError, TimerId};
use crate::time::{LocalDateTime, LocalDay, UtcOffset};

const TODAY: u8 = 0;
const OLDEST_STEPS_DAY: u8 = 6;
const OLDEST_HEART_RATE_DAY: u8 = 2;
const OLDEST_STRESS_DAY: u8 = 6;
const OLDEST_HRV_DAY: u8 = 7;
const OLDEST_TEMPERATURE_DAY: u8 = 7;
const TEMPERATURE_TIMEOUT_MS: u32 = 5_000;
const SECONDS_PER_DAY: u32 = 86_400;
const RING_CLOCK: UtcOffset = UtcOffset { minutes: 0 };

/// Days before today the sync reads; each history also stops at the oldest day the vendor app asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryDays(u8);

impl HistoryDays {
    pub const fn new(days: u8) -> Self {
        HistoryDays(days)
    }

    fn up_to(self, oldest_day: u8) -> u8 {
        self.0.min(oldest_day)
    }

    /// Today first, as the vendor app asks.
    fn newest_first(self, oldest_day: u8) -> impl Iterator<Item = u8> {
        TODAY..=self.up_to(oldest_day)
    }

    fn includes(self, days_ago: u8) -> bool {
        days_ago <= self.0
    }
}

/// The phone's local time when the sync runs; earlier days are taken at the same offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PhoneClock {
    pub(super) now: LocalDateTime,
    pub(super) offset: UtcOffset,
}

impl PhoneClock {
    fn day(&self, days_ago: u8) -> LocalDay {
        LocalDay {
            date: self.now.date().days_before(days_ago.into()),
            offset: self.offset,
        }
    }

    /// The ring's wall-clock time now, less whole days.
    fn ring_time(&self, days_ago: u8) -> Result<LocalSeconds, InstantOutOfRange> {
        self.now
            .instant(RING_CLOCK)
            .and_then(|now| now.0.checked_sub(u32::from(days_ago) * SECONDS_PER_DAY))
            .map(LocalSeconds)
            .ok_or(InstantOutOfRange)
    }
}

/// The vendor app's history order, one request in flight at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum History {
    Steps { days_ago: u8 },
    Sleep,
    HeartRate { days_ago: u8 },
    Temperature { oldest_day: u8 },
    Spo2,
    Stress { days_ago: u8 },
    Hrv { days_ago: u8 },
}

struct HistoryQuery {
    history: History,
    request: Outgoing,
}

/// Whether a reply frame ends the transfer that answers the current request.
enum Transfer {
    Continues,
    Ends,
}

impl Transfer {
    fn ends_when(is_last: bool) -> Self {
        if is_last {
            Transfer::Ends
        } else {
            Transfer::Continues
        }
    }
}

/// Steps, sleep, heart rate, temperature where the ring has it, SpO2, then stress and HRV where the ring has them.
pub(super) struct HistorySync {
    clock: PhoneClock,
    history_days: HistoryDays,
    queries: VecDeque<HistoryQuery>,
    heart_rate_frames: HistoryReceiver,
    periodic_frames: HistoryReceiver,
    collected: Vec<Sample>,
    answered: u32,
}

type Collected = Result<Transfer, SessionError>;

impl HistorySync {
    pub(super) fn new(
        clock: PhoneClock,
        history_days: HistoryDays,
        features: &Features,
    ) -> Result<Self, InstantOutOfRange> {
        let temperature = features.temperature.then_some(History::Temperature {
            oldest_day: history_days.up_to(OLDEST_TEMPERATURE_DAY),
        });
        let stress = features
            .stress
            .then(|| history_days.newest_first(OLDEST_STRESS_DAY))
            .into_iter()
            .flatten()
            .map(|days_ago| History::Stress { days_ago });
        let hrv = features
            .hrv
            .then(|| history_days.newest_first(OLDEST_HRV_DAY))
            .into_iter()
            .flatten()
            .map(|days_ago| History::Hrv { days_ago });
        let queries = history_days
            .newest_first(OLDEST_STEPS_DAY)
            .map(|days_ago| History::Steps { days_ago })
            .chain([History::Sleep])
            .chain(
                history_days
                    .newest_first(OLDEST_HEART_RATE_DAY)
                    .map(|days_ago| History::HeartRate { days_ago }),
            )
            .chain(temperature)
            .chain([History::Spo2])
            .chain(stress)
            .chain(hrv)
            .map(|history| history.query(clock))
            .collect::<Result<_, _>>()?;
        Ok(HistorySync {
            clock,
            history_days,
            queries,
            heart_rate_frames: HistoryReceiver::default(),
            periodic_frames: HistoryReceiver::default(),
            collected: Vec::new(),
            answered: 0,
        })
    }

    pub(super) fn current_request(&self) -> Option<&Outgoing> {
        self.queries.front().map(|query| &query.request)
    }

    /// The vendor ends a temperature transfer after 5 s even when today's frame never arrives.
    pub(super) fn current_timeout(&self) -> Option<u32> {
        self.queries
            .front()
            .filter(|query| matches!(query.history, History::Temperature { .. }))
            .map(|_| TEMPERATURE_TIMEOUT_MS)
    }

    /// Names the timer of the current request, so one started for an earlier request is told apart.
    pub(super) fn current_timer(&self) -> TimerId {
        TimerId(self.answered)
    }

    /// Ends the current transfer with what arrived so far.
    pub(super) fn end_current(&mut self) -> Vec<Sample> {
        self.queries.pop_front();
        self.answered += 1;
        std::mem::take(&mut self.collected)
    }

    /// The samples of the transfer that answers the current request once it ends, else `None`.
    pub(super) fn take(&mut self, reply: &Reply) -> Result<Option<Vec<Sample>>, SessionError> {
        let answered = self
            .queries
            .front()
            .filter(|query| reply.answers(&query.request))
            .map(|query| query.history);
        let Some(history) = answered else {
            return Ok(None);
        };
        match self.collect(history, reply)? {
            Transfer::Continues => Ok(None),
            Transfer::Ends => Ok(Some(self.end_current())),
        }
    }

    fn collect(&mut self, history: History, reply: &Reply) -> Collected {
        match (history, reply) {
            (History::Steps { .. }, Reply::Command(frame)) => self.collect_steps(&frame.payload),
            (History::Sleep, Reply::LargeData(frame)) => self.collect_sleep(&frame.payload),
            (History::HeartRate { days_ago }, Reply::Command(frame)) => {
                self.collect_heart_rate(days_ago, &frame.payload)
            }
            (History::Temperature { .. }, Reply::LargeData(frame)) => {
                self.collect_temperature(&frame.payload)
            }
            (History::Spo2, Reply::LargeData(frame)) => self.collect_spo2(&frame.payload),
            (History::Stress { days_ago }, Reply::Command(frame)) => {
                self.collect_stress(days_ago, &frame.payload)
            }
            (History::Hrv { days_ago }, Reply::Command(frame)) => {
                self.collect_hrv(days_ago, &frame.payload)
            }
            _ => Ok(Transfer::Continues),
        }
    }

    /// Each quarter hour is anchored on its record's own date.
    fn collect_steps(&mut self, payload: &Payload) -> Collected {
        match decode_step_frame(payload)? {
            StepFrame::NoData => Ok(Transfer::Ends),
            StepFrame::Header => Ok(Transfer::Continues),
            StepFrame::Record { record, is_last } => {
                self.collected
                    .extend(step_samples(&[record], self.clock.offset)?);
                Ok(Transfer::ends_when(is_last))
            }
        }
    }

    /// One reply holds every stored night; nights woken from before the history days are left out.
    fn collect_sleep(&mut self, payload: &[u8]) -> Collected {
        let (clock, history_days) = (self.clock, self.history_days);
        for night in decode_sleep(payload)?
            .iter()
            .filter(|night| history_days.includes(night.day_offset))
        {
            self.collected
                .extend(night.samples(clock.day(night.day_offset))?);
        }
        Ok(Transfer::Ends)
    }

    fn collect_heart_rate(&mut self, days_ago: u8, payload: &Payload) -> Collected {
        match self.heart_rate_frames.push(payload)? {
            HistoryTransfer::InProgress => Ok(Transfer::Continues),
            HistoryTransfer::NoData => Ok(Transfer::Ends),
            HistoryTransfer::Complete(frames) => {
                let day = decode_heart_rate_history(&frames)?;
                self.collected
                    .extend(day.samples(self.clock.day(days_ago))?);
                Ok(Transfer::Ends)
            }
        }
    }

    fn collect_stress(&mut self, days_ago: u8, payload: &Payload) -> Collected {
        match self.periodic_frames.push(payload)? {
            HistoryTransfer::InProgress => Ok(Transfer::Continues),
            HistoryTransfer::NoData => Ok(Transfer::Ends),
            HistoryTransfer::Complete(frames) => {
                let day = decode_periodic_history(&frames)?;
                self.collected
                    .extend(day.stress_samples(self.clock.day(days_ago))?);
                Ok(Transfer::Ends)
            }
        }
    }

    fn collect_hrv(&mut self, days_ago: u8, payload: &Payload) -> Collected {
        match self.periodic_frames.push(payload)? {
            HistoryTransfer::InProgress => Ok(Transfer::Continues),
            HistoryTransfer::NoData => Ok(Transfer::Ends),
            HistoryTransfer::Complete(frames) => {
                let day = decode_periodic_history(&frames)?;
                self.collected
                    .extend(day.hrv_samples(self.clock.day(days_ago))?);
                Ok(Transfer::Ends)
            }
        }
    }

    /// One frame per day, oldest first; today's ends it, or the timeout when today's never comes.
    fn collect_temperature(&mut self, payload: &[u8]) -> Collected {
        let series = decode_temperature_series(payload)?;
        self.collected
            .extend(series.samples(self.clock.day(series.day_offset))?);
        Ok(Transfer::ends_when(series.is_last()))
    }

    /// One reply holds every stored day; days before the history days are left out.
    fn collect_spo2(&mut self, payload: &[u8]) -> Collected {
        let (clock, history_days) = (self.clock, self.history_days);
        for day in decode_spo2_history(payload)?
            .iter()
            .filter(|day| history_days.includes(day.day_offset))
        {
            self.collected
                .extend(day.samples(clock.day(day.day_offset))?);
        }
        Ok(Transfer::Ends)
    }
}

impl History {
    fn query(self, clock: PhoneClock) -> Result<HistoryQuery, InstantOutOfRange> {
        let request = match self {
            History::Steps { days_ago } => Outgoing::Command(steps_request(days_ago)),
            History::Sleep => Outgoing::LargeData(sleep_request()),
            History::HeartRate { days_ago } => {
                Outgoing::Command(heart_rate_history_request(clock.ring_time(days_ago)?))
            }
            History::Temperature { oldest_day } => {
                Outgoing::LargeData(temperature_series_request(oldest_day))
            }
            History::Spo2 => Outgoing::LargeData(spo2_history_request()),
            History::Stress { days_ago } => Outgoing::Command(stress_history_request(days_ago)),
            History::Hrv { days_ago } => Outgoing::Command(hrv_history_request(days_ago)),
        };
        Ok(HistoryQuery {
            history: self,
            request,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::decode_features;
    use crate::qc_ring::frame::padded_payload;

    const CLOCK: PhoneClock = PhoneClock {
        now: LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 10,
            minute: 0,
            second: 0,
        },
        offset: UtcOffset { minutes: 330 },
    };
    const A_FORTNIGHT: HistoryDays = HistoryDays::new(14);

    fn with_temperature() -> Features {
        decode_features(&padded_payload(&[1]))
    }

    fn histories(sync: &HistorySync) -> Vec<History> {
        sync.queries.iter().map(|query| query.history).collect()
    }

    #[test]
    fn asks_for_steps_back_to_six_days_at_most() {
        let sync = HistorySync::new(CLOCK, A_FORTNIGHT, &with_temperature()).unwrap();
        let steps = histories(&sync)
            .into_iter()
            .filter(|history| matches!(history, History::Steps { .. }))
            .count();

        assert_eq!(steps, 7);
    }

    #[test]
    fn asks_for_heart_rate_back_to_two_days_at_most() {
        let sync = HistorySync::new(CLOCK, A_FORTNIGHT, &with_temperature()).unwrap();
        let heart_rate = histories(&sync)
            .into_iter()
            .filter(|history| matches!(history, History::HeartRate { .. }))
            .count();

        assert_eq!(heart_rate, 3);
    }

    #[test]
    fn asks_for_temperature_back_to_seven_days_at_most() {
        let sync = HistorySync::new(CLOCK, A_FORTNIGHT, &with_temperature()).unwrap();
        let temperature = sync
            .queries
            .iter()
            .find(|query| matches!(query.history, History::Temperature { .. }))
            .map(|query| query.request.clone());

        assert_eq!(
            temperature,
            Some(Outgoing::LargeData(vec![
                0xBC, 0x25, 0x01, 0x00, 0xFE, 0x82, 0x07
            ]))
        );
    }

    #[test]
    fn skips_temperature_on_a_ring_without_it() {
        let sync = HistorySync::new(CLOCK, A_FORTNIGHT, &decode_features(&[0; 14])).unwrap();

        assert!(
            !histories(&sync)
                .iter()
                .any(|history| matches!(history, History::Temperature { .. }))
        );
    }

    #[test]
    fn asks_for_stress_back_to_six_days_when_the_ring_has_it() {
        let features = decode_features(&padded_payload(&[
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
        ]));
        let sync = HistorySync::new(CLOCK, A_FORTNIGHT, &features).unwrap();
        let stress = histories(&sync)
            .into_iter()
            .filter(|history| matches!(history, History::Stress { .. }))
            .count();

        assert_eq!(stress, 7);
    }

    #[test]
    fn skips_stress_on_a_ring_without_it() {
        let sync = HistorySync::new(CLOCK, A_FORTNIGHT, &decode_features(&[0; 14])).unwrap();

        assert!(
            !histories(&sync)
                .iter()
                .any(|history| matches!(history, History::Stress { .. }))
        );
    }

    #[test]
    fn asks_for_hrv_back_to_seven_days_when_the_ring_has_it() {
        let features = decode_features(&padded_payload(&[
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x20,
        ]));
        let sync = HistorySync::new(CLOCK, A_FORTNIGHT, &features).unwrap();
        let hrv = histories(&sync)
            .into_iter()
            .filter(|history| matches!(history, History::Hrv { .. }))
            .count();

        assert_eq!(hrv, 8);
    }

    #[test]
    fn skips_hrv_on_a_ring_without_it() {
        let sync = HistorySync::new(CLOCK, A_FORTNIGHT, &decode_features(&[0; 14])).unwrap();

        assert!(
            !histories(&sync)
                .iter()
                .any(|history| matches!(history, History::Hrv { .. }))
        );
    }
}
