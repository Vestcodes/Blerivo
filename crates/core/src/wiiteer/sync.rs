use super::Error;
use super::commands::battery_request;
use super::frame::decode_frame;
use super::history::{History, HistoryKind, Spo2Day, decode_history, history_request};
use super::link::Link;
use crate::readings::Sample;
use crate::session::{Request, SessionError};
use crate::time::{LocalDateTime, UtcOffset};

const QUIET_WINDOW_MS: u32 = 3_000;
const WAIT_FOR_FIRST_FRAME_MS: u32 = 30_000;
const QUIET_WINDOWS_BEFORE_GIVING_UP: u32 = WAIT_FOR_FIRST_FRAME_MS / QUIET_WINDOW_MS;

/// The phone's local time when the sync runs; the history is placed at its offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PhoneClock {
    pub(super) now: LocalDateTime,
    pub(super) offset: UtcOffset,
}

impl PhoneClock {
    /// The vendor app zeroes today's SpO2 hours after the current one.
    fn spo2_until_this_hour(&self, day: Spo2Day) -> Spo2Day {
        if day.date == self.now.date() {
            let now = self.now.minute_of_day();
            let readings = day
                .readings
                .into_iter()
                .filter(|reading| reading.starts_at <= now)
                .collect();
            return Spo2Day { readings, ..day };
        }
        day
    }
}

/// No frame ends the 1216 stream: like the vendor app, it ends 3 s after the last frame, or 30 s before the first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HistorySync {
    clock: PhoneClock,
    listening: Listening,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listening {
    BeforeFirstFrame { quiet_windows: u32 },
    SinceLastWindow { heard: bool },
}

impl HistorySync {
    pub(super) fn new(clock: PhoneClock) -> Self {
        HistorySync {
            clock,
            listening: Listening::BeforeFirstFrame { quiet_windows: 0 },
        }
    }

    /// The samples of one 1216 notification; every frame there keeps the stream open, whatever it holds.
    pub(super) fn take(&mut self, notification: &[u8]) -> Result<Vec<Sample>, SessionError> {
        self.listening = Listening::SinceLastWindow { heard: true };
        match decode_frame(notification) {
            Ok(frame) if frame.answers(&history_request(HistoryKind::All)) => {
                self.samples(&frame.payload)
            }
            _ => Ok(Vec::new()),
        }
    }

    /// The listening that follows a closed window, or `None` once the stream has ended.
    pub(super) fn after_window(self) -> Option<Self> {
        let listening = self.listening.after_window()?;
        Some(HistorySync { listening, ..self })
    }

    /// A night's segments keep clock times without saying which day they fall on, so sleep gives no samples.
    fn samples(&self, payload: &[u8]) -> Result<Vec<Sample>, SessionError> {
        let offset = self.clock.offset;
        match decode_history(payload) {
            Ok(History::Activity(half_day)) => Ok(half_day.samples(offset)?),
            Ok(History::HeartRate(half_day)) => Ok(half_day.samples(offset)?),
            Ok(History::Spo2(day)) => Ok(self.clock.spo2_until_this_hour(day).samples(offset)?),
            Ok(History::Sleep(_)) | Err(Error::UnsupportedHistory { .. }) => Ok(Vec::new()),
            Err(error) => Err(error.into()),
        }
    }
}

impl Listening {
    fn after_window(self) -> Option<Listening> {
        match self {
            Listening::BeforeFirstFrame { quiet_windows } => {
                let quiet_windows = quiet_windows + 1;
                (quiet_windows < QUIET_WINDOWS_BEFORE_GIVING_UP)
                    .then_some(Listening::BeforeFirstFrame { quiet_windows })
            }
            Listening::SinceLastWindow { heard } => {
                heard.then_some(Listening::SinceLastWindow { heard: false })
            }
        }
    }
}

/// A pause, then a battery request whose reply closes the window; the vendor reads it every 180 s as a keep-alive.
pub(super) fn quiet_window(link: Link) -> Vec<Request> {
    let mut requests = vec![Request::Pause {
        milliseconds: QUIET_WINDOW_MS,
    }];
    requests.extend(link.send(battery_request()));
    requests
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::time::UnixSeconds;
    use crate::wiiteer::encode_frame;

    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const CLOCK: PhoneClock = PhoneClock {
        now: NOVEMBER_29_2026_10_AM,
        offset: UtcOffset { minutes: 330 },
    };

    fn history_frame(payload: &[u8]) -> Vec<u8> {
        encode_frame(0x28, payload).unwrap_or_default()
    }

    fn spo2_of_november_28() -> Vec<u8> {
        let mut percents = [0; 24];
        percents[0] = 98;
        percents[10] = 96;
        percents[11] = 97;
        percents[23] = 95;
        let mut payload = vec![0x11, 26, 11, 28];
        payload.extend(percents);
        history_frame(&payload)
    }

    fn oxygen(start: u32, percent: u8) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + 3_600),
            measurement: Measurement::OxygenSaturation { percent },
        }
    }

    fn take(notification: &[u8]) -> Result<Vec<Sample>, Option<Error>> {
        HistorySync::new(CLOCK)
            .take(notification)
            .map_err(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn keeps_every_hour_of_an_earlier_spo2_day() {
        assert_eq!(
            take(&spo2_of_november_28()),
            Ok(vec![
                oxygen(1_795_804_200, 98),
                oxygen(1_795_840_200, 96),
                oxygen(1_795_843_800, 97),
                oxygen(1_795_887_000, 95),
            ])
        );
    }

    #[test]
    fn ignores_a_history_subtype_it_does_not_know() {
        assert_eq!(take(&history_frame(&[0x0D])), Ok(Vec::new()));
    }

    #[test]
    fn rejects_a_cut_heart_rate_page() {
        assert_eq!(
            take(&history_frame(&[0x0C, 1, 26, 11, 29, 72])),
            Err(Some(Error::PayloadTooShort {
                length: 6,
                minimum: 149
            }))
        );
    }

    #[test]
    fn waits_ten_quiet_windows_for_the_first_frame() {
        let windows =
            std::iter::successors(Some(HistorySync::new(CLOCK)), |sync| sync.after_window());

        assert_eq!(windows.count(), 10);
    }
}
