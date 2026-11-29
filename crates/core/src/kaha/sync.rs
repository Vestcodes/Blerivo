use std::collections::VecDeque;

use super::Error;
use super::activity::{
    calorie_day_request, decode_interval_series, distance_day_request, distance_samples,
    energy_samples,
};
use super::frame::Frame;
use super::heart_rate::{
    decode_blood_pressure_history, decode_heart_rate_history, heart_rate_history_request,
};
use super::history::{LAST_HOUR, OLDEST_DAY_OFFSET};
use super::sleep::{decode_sleep_window, sleep_window_request, sleep_window_samples};
use super::steps::{decode_five_minute_steps, five_minute_steps_request};
use super::vitals::{
    decode_skin_temperature_history, decode_spo2_history, decode_stress_history, hrv_samples,
    skin_temperature_history_request, spo2_history_request, stress_history_request, stress_samples,
};
use crate::readings::{Sample, slot_samples};
use crate::session::SessionError;
use crate::time::{LocalDateTime, LocalDay, UtcOffset};

const TODAY: u8 = 0;
const FIRST_HOUR: u8 = 0;
const NOON: u8 = 12;
const LAST_SLEEP_HOUR: u8 = 11;
const OPEN_SLEEP_WINDOW: u8 = 0;
const SLOT_MINUTES: u16 = 5;

/// A history the watch keeps by day; which ones a watch type keeps follows its measurement types in the atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum History {
    Steps,
    Sleep,
    HeartRate,
    SkinTemperature,
    Spo2,
    Stress,
    Distance,
    Calories,
}

/// The vendor app's order, without rr, manual SpO2 and sport sessions.
const SYNC_ORDER: [History; 8] = [
    History::Steps,
    History::Sleep,
    History::HeartRate,
    History::SkinTemperature,
    History::Spo2,
    History::Stress,
    History::Distance,
    History::Calories,
];

/// Days before today the sync fetches, at most the six the watch keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryDays(u8);

impl HistoryDays {
    pub const fn new(days: u8) -> Self {
        if days > OLDEST_DAY_OFFSET {
            HistoryDays(OLDEST_DAY_OFFSET)
        } else {
            HistoryDays(days)
        }
    }

    /// The vendor app asks for the oldest day first.
    fn oldest_first(self) -> impl Iterator<Item = u8> {
        (TODAY..=self.0).rev()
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

    /// Today's series runs to the current hour, earlier days to 23.
    fn last_hour(&self, days_ago: u8) -> u8 {
        if days_ago == TODAY {
            self.now.hour
        } else {
            LAST_HOUR
        }
    }

    /// Past noon the vendor app counts sleep windows from one further back.
    fn sleep_window(&self, nights_ago: u8) -> u8 {
        nights_ago + u8::from(self.now.hour >= NOON)
    }

    /// The window still open runs to the current hour, closed ones to 11.
    fn last_sleep_hour(&self, window: u8) -> u8 {
        if window == OPEN_SLEEP_WINDOW {
            self.now.hour
        } else {
            LAST_SLEEP_HOUR
        }
    }
}

/// The history requests in the vendor app's order, one in flight at a time.
pub(super) struct HistorySync {
    queries: VecDeque<HistoryQuery>,
}

/// A request and the local day its reply is anchored on.
struct HistoryQuery {
    history: History,
    frame: Vec<u8>,
    day: LocalDay,
}

type DayRequest = fn(u8, u8, u8) -> Result<Vec<u8>, Error>;

impl HistorySync {
    pub(super) fn new(
        clock: PhoneClock,
        days: HistoryDays,
        histories: &[History],
    ) -> Result<Self, Error> {
        let queries = SYNC_ORDER
            .into_iter()
            .filter(|history| histories.contains(history))
            .flat_map(|history| {
                days.oldest_first()
                    .map(move |days_ago| history.query(days_ago, clock))
            })
            .filter_map(Result::transpose)
            .collect::<Result<_, _>>()?;
        Ok(HistorySync { queries })
    }

    pub(super) fn current_request(&self) -> Option<&[u8]> {
        self.queries.front().map(|query| query.frame.as_slice())
    }

    /// The samples of the reply to the current request, or `None` for a frame that does not answer it.
    pub(super) fn take(&mut self, reply: &Frame) -> Result<Option<Vec<Sample>>, SessionError> {
        match self.queries.front() {
            Some(query) if reply.answers(&query.frame) => {
                let samples = query.history.samples(&reply.payload, query.day)?;
                self.queries.pop_front();
                Ok(Some(samples))
            }
            _ => Ok(None),
        }
    }
}

impl History {
    /// `None` for a sleep window older than the watch keeps.
    fn query(self, days_ago: u8, clock: PhoneClock) -> Result<Option<HistoryQuery>, Error> {
        match self {
            History::Steps => day_query(self, five_minute_steps_request, days_ago, clock),
            History::Sleep => night_query(days_ago, clock),
            History::HeartRate => day_query(self, heart_rate_history_request, days_ago, clock),
            History::SkinTemperature => {
                day_query(self, skin_temperature_history_request, days_ago, clock)
            }
            History::Spo2 => day_query(self, spo2_history_request, days_ago, clock),
            History::Stress => day_query(self, stress_history_request, days_ago, clock),
            History::Distance => whole_day_query(self, distance_day_request, days_ago, clock),
            History::Calories => whole_day_query(self, calorie_day_request, days_ago, clock),
        }
    }

    fn samples(self, payload: &[u8], day: LocalDay) -> Result<Vec<Sample>, SessionError> {
        let samples = match self {
            History::Steps => slot_samples(
                day,
                &decode_five_minute_steps(payload, FIRST_HOUR)?,
                SLOT_MINUTES,
            ),
            History::Sleep => sleep_window_samples(day, &decode_sleep_window(payload)?),
            History::HeartRate => Ok(heart_rate_and_blood_pressure(payload, day)?),
            History::SkinTemperature => slot_samples(
                day,
                &decode_skin_temperature_history(payload, FIRST_HOUR)?,
                SLOT_MINUTES,
            ),
            History::Spo2 => {
                slot_samples(day, &decode_spo2_history(payload, FIRST_HOUR), SLOT_MINUTES)
            }
            History::Stress => Ok(stress_and_hrv(payload, day)?),
            History::Distance => distance_samples(day, &decode_interval_series(payload)?),
            History::Calories => energy_samples(day, &decode_interval_series(payload)?),
        };
        Ok(samples?)
    }
}

/// One stress reply carries both the stress scores and the HRV.
fn stress_and_hrv(payload: &[u8], day: LocalDay) -> Result<Vec<Sample>, SessionError> {
    let records = decode_stress_history(payload, FIRST_HOUR)?;
    let mut samples = stress_samples(day, &records)?;
    samples.extend(hrv_samples(day, &records)?);
    Ok(samples)
}

/// One reply carries both; the vendor app cuts its blood pressure history from the heart-rate reply.
fn heart_rate_and_blood_pressure(
    payload: &[u8],
    day: LocalDay,
) -> Result<Vec<Sample>, SessionError> {
    let mut samples = slot_samples(
        day,
        &decode_heart_rate_history(payload, FIRST_HOUR)?,
        SLOT_MINUTES,
    )?;
    samples.extend(slot_samples(
        day,
        &decode_blood_pressure_history(payload, FIRST_HOUR)?,
        SLOT_MINUTES,
    )?);
    Ok(samples)
}

/// A whole day from midnight, `days_ago` days back.
fn day_query(
    history: History,
    request: DayRequest,
    days_ago: u8,
    clock: PhoneClock,
) -> Result<Option<HistoryQuery>, Error> {
    let frame = request(days_ago, FIRST_HOUR, clock.last_hour(days_ago))?;
    Ok(Some(HistoryQuery {
        history,
        frame,
        day: clock.day(days_ago),
    }))
}

/// A request that takes only the day, `days_ago` days back.
fn whole_day_query(
    history: History,
    request: fn(u8) -> Result<Vec<u8>, Error>,
    days_ago: u8,
    clock: PhoneClock,
) -> Result<Option<HistoryQuery>, Error> {
    Ok(Some(HistoryQuery {
        history,
        frame: request(days_ago)?,
        day: clock.day(days_ago),
    }))
}

/// The night that ends `nights_ago` mornings back; its window opens at noon the day before.
fn night_query(nights_ago: u8, clock: PhoneClock) -> Result<Option<HistoryQuery>, Error> {
    let window = clock.sleep_window(nights_ago);
    if window > OLDEST_DAY_OFFSET {
        return Ok(None);
    }
    let frame = sleep_window_request(window, clock.last_sleep_hour(window))?;
    Ok(Some(HistoryQuery {
        history: History::Sleep,
        frame,
        day: clock.day(nights_ago + 1),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn clock_at(hour: u8) -> PhoneClock {
        PhoneClock {
            now: LocalDateTime {
                year: 2026,
                month: 11,
                day: 29,
                hour,
                minute: 0,
                second: 0,
            },
            offset: INDIA,
        }
    }

    fn reply(command: u8, payload: &[u8]) -> Frame {
        Frame {
            class: 0x81,
            command,
            payload: payload.to_vec(),
        }
    }

    fn sync(hour: u8, days: u8, histories: &[History]) -> HistorySync {
        HistorySync::new(clock_at(hour), HistoryDays::new(days), histories).unwrap_or(HistorySync {
            queries: VecDeque::new(),
        })
    }

    #[test]
    fn caps_history_days_at_the_six_the_watch_keeps() {
        assert_eq!(HistoryDays::new(9), HistoryDays(6));
    }

    #[test]
    fn asks_only_the_kept_histories_in_the_vendor_order() {
        let sync = sync(10, 0, &[History::Spo2, History::Steps]);

        assert_eq!(
            sync.current_request(),
            Some([0x01, 0x06, 0x07, 0x00, 0x00, 0x00, 0x0A].as_slice())
        );
    }

    #[test]
    fn asks_stress_after_spo2_with_the_read_mode() {
        let mut sync = sync(10, 0, &[History::Stress, History::Spo2]);
        let _ = sync.take(&reply(0x26, &[0x62]));

        assert_eq!(
            sync.current_request(),
            Some([0x01, 0xAA, 0x08, 0x00, 0x40, 0x00, 0x00, 0x0A].as_slice())
        );
    }

    #[test]
    fn asks_past_noon_for_last_night_one_window_further_back() {
        let sync = sync(15, 0, &[History::Sleep]);

        assert_eq!(
            sync.current_request(),
            Some([0x01, 0x0C, 0x07, 0x00, 0x01, 0x0C, 0x0B].as_slice())
        );
    }

    #[test]
    fn leaves_out_a_night_whose_window_the_watch_no_longer_keeps() {
        let sync = sync(15, 6, &[History::Sleep]);

        assert_eq!(sync.queries.len(), 6);
    }

    #[test]
    fn rejects_a_phone_clock_hour_past_23() {
        let result = HistorySync::new(clock_at(24), HistoryDays::new(0), &[History::Steps]);

        assert_eq!(
            result.err(),
            Some(Error::InvalidHourRange {
                start_hour: 0,
                end_hour: 24
            })
        );
    }

    #[test]
    fn leaves_a_reply_to_another_request_for_later() {
        let mut sync = sync(10, 0, &[History::Steps]);

        assert_eq!(
            sync.take(&reply(0x02, &[72, 0xFF, 0xFF, 0x00])).ok(),
            Some(None)
        );
    }

    #[test]
    fn fails_on_a_malformed_reply_to_the_current_request() {
        let mut sync = sync(10, 0, &[History::Steps]);

        assert!(sync.take(&reply(0x06, &[0x0A, 0x00, 0x01])).is_err());
    }
}
