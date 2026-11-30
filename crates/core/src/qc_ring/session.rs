use super::link::{Link, Outgoing, Replies, Reply};
use super::live::{LiveChannel, LiveMoment};
use super::sync::{HistoryDays, HistorySync, PhoneClock};
use super::{CommandFrame, bind_command, decode_features, set_time_command};
use crate::readings::Sample;
use crate::session::{
    Characteristic, Clock, Event, LiveSettings, Progress, Request, Session, SessionError, TimerId,
    UnsupportedMeasurement,
};
use crate::time::{LocalDateTime, UtcOffset};

/// What the phone knows before it connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time, which the ring keeps without a time zone.
    pub now: LocalDateTime,
    /// The offset in force now; ring times turn into instants with it.
    pub offset: UtcOffset,
    pub history_days: HistoryDays,
}

impl SessionConfig {
    fn phone_clock(&self) -> PhoneClock {
        PhoneClock {
            now: self.now,
            offset: self.offset,
        }
    }
}

/// One QC ring session: subscribe, send the bind-success frame, set the clock, then pull the history or stream
/// a live measurement.
pub struct QcRingSession {
    config: SessionConfig,
    purpose: Purpose,
    replies: Replies,
    step: Step,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveStream),
}

/// A live channel, and the clock that dates its readings.
#[derive(Clone, Copy)]
struct LiveStream {
    channel: LiveChannel,
    clock: Clock,
}

enum Step {
    AwaitingServices,
    SettingClock {
        link: Link,
        request: Vec<u8>,
    },
    Syncing(Link, HistorySync),
    /// `last_value` is the raw value of the latest measurement reading, which the stop frame echoes.
    Streaming {
        link: Link,
        stream: LiveStream,
        last_value: u8,
    },
    /// Waits until the stop frame is written; the ring does not answer it.
    Closing,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl QcRingSession {
    pub fn new(config: SessionConfig) -> Self {
        QcRingSession {
            config,
            purpose: Purpose::History,
            replies: Replies::default(),
            step: Step::AwaitingServices,
        }
    }

    /// Streams heart rate, SpO2 or stress until stopped, or the day's activity totals the ring pushes.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let stream = LiveStream {
            channel: LiveChannel::try_from(live.measurement)?,
            clock: live.clock,
        };
        Ok(QcRingSession {
            purpose: Purpose::Live(stream),
            ..Self::new(config)
        })
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                self.connect(&characteristics)
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) => self.receive(step, characteristic, &value),
            (Step::Syncing(link, history), Event::TimerFired(timer)) => {
                time_out(link, history, timer)
            }
            (Step::Closing, Event::Written(_)) => Ok((Step::Finished, finished())),
            (step, _) => unchanged(step),
        }
    }

    /// The bind-success frame takes no reply, so the clock follows it; its reply carries the feature flags.
    fn connect(&self, characteristics: &[Characteristic]) -> Advance {
        let link = Link::for_ring(characteristics)?;
        let set_time = set_time_command(self.config.now)?;
        let mut requests = link.subscriptions();
        requests.extend(link.send(Outgoing::Command(bind_command())));
        requests.extend(link.send(Outgoing::Command(set_time.clone())));
        let step = Step::SettingClock {
            link,
            request: set_time,
        };
        Ok((step, requesting(requests)))
    }

    fn receive(&mut self, step: Step, characteristic: Characteristic, value: &[u8]) -> Advance {
        match (step, self.replies.push(characteristic, value)) {
            (Step::SettingClock { link, request }, Some(Reply::Command(frame)))
                if frame.answers(&request) =>
            {
                self.start(link, &frame)
            }
            (Step::Syncing(link, history), Some(reply)) => {
                take_history_reply(link, history, &reply)
            }
            (
                Step::Streaming {
                    link,
                    stream,
                    last_value,
                },
                Some(Reply::Command(frame)),
            ) => self.take_live_frame(link, stream, last_value, &frame),
            (step, _) => unchanged(step),
        }
    }

    fn start(&self, link: Link, set_time_reply: &CommandFrame) -> Advance {
        match self.purpose {
            Purpose::History => self.start_history(link, set_time_reply),
            Purpose::Live(stream) => {
                let requests = stream
                    .channel
                    .start_request()
                    .map(|frame| link.send(Outgoing::Command(frame)))
                    .unwrap_or_default();
                let step = Step::Streaming {
                    link,
                    stream,
                    last_value: 0,
                };
                Ok((step, requesting(requests)))
            }
        }
    }

    /// A failed measurement fails the session; frames that are not the channel's readings go by unread.
    fn take_live_frame(
        &self,
        link: Link,
        stream: LiveStream,
        last_value: u8,
        frame: &CommandFrame,
    ) -> Advance {
        let moment = LiveMoment {
            now: (stream.clock)(),
            offset: self.config.offset,
        };
        let taken = stream.channel.take(frame, moment)?;
        let step = Step::Streaming {
            link,
            stream,
            last_value: taken.value.unwrap_or(last_value),
        };
        let progress = Progress {
            samples: taken.samples,
            ..Progress::default()
        };
        Ok((step, progress))
    }

    /// The vendor ignores the reply's error flag; its feature flags decide whether temperature is synced.
    fn start_history(&self, link: Link, set_time_reply: &CommandFrame) -> Advance {
        let features = decode_features(&set_time_reply.payload);
        let history = HistorySync::new(
            self.config.phone_clock(),
            self.config.history_days,
            &features,
        )?;
        ask_next(link, history, Vec::new())
    }
}

impl Session for QcRingSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    /// A live measurement closes once its stop frame is written; the activity totals need no stop.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Streaming {
            link,
            stream,
            last_value,
        } = std::mem::replace(&mut self.step, Step::Finished)
        else {
            return Ok(finished());
        };
        let Some(stop) = stream.channel.stop_request(last_value) else {
            return Ok(finished());
        };
        self.step = Step::Closing;
        Ok(requesting(link.send(Outgoing::Command(stop))))
    }
}

fn take_history_reply(link: Link, mut history: HistorySync, reply: &Reply) -> Advance {
    let Some(samples) = history.take(reply)? else {
        return unchanged(Step::Syncing(link, history));
    };
    ask_next(link, history, samples)
}

/// A timer started for an earlier request, or for a request that takes none, changes nothing.
fn time_out(link: Link, mut history: HistorySync, timer: TimerId) -> Advance {
    let is_current = history.current_timeout().is_some() && history.current_timer() == timer;
    if is_current {
        let samples = history.end_current();
        return ask_next(link, history, samples);
    }
    unchanged(Step::Syncing(link, history))
}

/// Hands over a transfer's samples with the next request, or finishes once every request is answered.
fn ask_next(link: Link, history: HistorySync, samples: Vec<Sample>) -> Advance {
    let Some(request) = history.current_request().cloned() else {
        let progress = Progress {
            samples,
            ..finished()
        };
        return Ok((Step::Finished, progress));
    };
    let mut requests = link.send(request);
    requests.extend(
        history
            .current_timeout()
            .map(|milliseconds| Request::StartTimer {
                id: history.current_timer(),
                milliseconds,
            }),
    );
    let progress = Progress {
        samples,
        ..requesting(requests)
    };
    Ok((Step::Syncing(link, history), progress))
}

fn unchanged(step: Step) -> Advance {
    Ok((step, Progress::default()))
}

fn requesting(requests: Vec<Request>) -> Progress {
    Progress {
        requests,
        ..Progress::default()
    }
}

fn finished() -> Progress {
    Progress {
        finished: true,
        ..Progress::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::Error;
    use crate::qc_ring::link::fixtures::{
        COMMANDS, LARGE_DATA_REPLIES, LARGE_DATA_REQUESTS, REPLIES, RING,
    };
    use crate::qc_ring::{
        RingMeasurement, encode_command_frame, start_measurement_command, stop_measurement_command,
    };
    use crate::readings::{Measurement, Sample, SleepStage};
    use crate::session::LiveMeasurement;
    use crate::time::UnixSeconds;

    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const CONFIG: SessionConfig = SessionConfig {
        now: NOVEMBER_29_2026_10_AM,
        offset: UtcOffset { minutes: 330 },
        history_days: HistoryDays::new(1),
    };
    const BIND_SUCCESS: [u8; 16] = [0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10];
    const SET_TIME: [u8; 16] = [
        0x01, 0x26, 0x11, 0x29, 0x10, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0x72,
    ];
    const SET_TIME_REPLY_WITH_TEMPERATURE_STRESS_AND_HRV: [u8; 16] =
        [0x01, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x30, 0x32];
    const LIVE_ACTIVITY: [u8; 16] = [0x73, 0x12, 0, 0, 0x64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xE9];
    const PACKAGE_LENGTH: [u8; 16] = [0x2F, 0xF4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x23];
    const STEPS_TODAY: [u8; 16] = [
        0x43, 0x00, 0x0F, 0x00, 0x5F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xB1,
    ];
    const SLEEP_REQUEST: [u8; 7] = [0xBC, 0x27, 0x01, 0x00, 0xFF, 0x00, 0xFF];
    const HEART_RATE_TODAY: [u8; 16] = [
        0x15, 0xA0, 0xF7, 0x0B, 0x6B, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x22,
    ];
    const HEART_RATE_YESTERDAY: [u8; 16] = [
        0x15, 0x20, 0xA6, 0x0A, 0x6B, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x50,
    ];
    const TEMPERATURE_SINCE_YESTERDAY: [u8; 7] = [0xBC, 0x25, 0x01, 0x00, 0x7E, 0x80, 0x01];
    const STRESS_TODAY: [u8; 16] = [0x37, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x37];
    const STRESS_YESTERDAY: [u8; 16] = [0x37, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x38];
    const HRV_TODAY: [u8; 16] = [0x39, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x39];
    const HRV_YESTERDAY: [u8; 16] = [0x39, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x3A];
    const SPO2_REQUEST: [u8; 7] = [0xBC, 0x2A, 0x01, 0x00, 0xFF, 0x00, 0xFF];
    const SPO2_REPLY_HEADER: [u8; 6] = [0xBC, 0x2A, 0x62, 0x00, 0x4F, 0x2B];
    const SPO2_RECORD_LENGTH: usize = 49;

    fn command(value: &[u8]) -> Request {
        Request::Write {
            characteristic: COMMANDS,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn large_data(value: &[u8]) -> Request {
        Request::Write {
            characteristic: LARGE_DATA_REQUESTS,
            value: value.to_vec(),
            with_response: false,
        }
    }

    fn replied(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: REPLIES,
            value: value.to_vec(),
        }
    }

    fn connected_session() -> QcRingSession {
        let mut session = QcRingSession::new(CONFIG);
        let _ = session.handle(Event::Connected {
            characteristics: RING.to_vec(),
        });
        session
    }

    fn error_after(session: &mut QcRingSession, event: Event) -> Option<Error> {
        session
            .handle(event)
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_phone_clock_outside_2000_to_2099() {
        let config = SessionConfig {
            now: LocalDateTime {
                year: 2100,
                ..NOVEMBER_29_2026_10_AM
            },
            ..CONFIG
        };
        let mut session = QcRingSession::new(config);

        assert_eq!(
            error_after(
                &mut session,
                Event::Connected {
                    characteristics: RING.to_vec(),
                }
            ),
            Some(Error::YearOutOfRange { year: 2100 })
        );
    }

    #[test]
    fn rejects_a_step_record_whose_date_is_not_bcd() {
        let mut session = connected_session();
        let _ = session.handle(replied(&SET_TIME_REPLY_WITH_TEMPERATURE_STRESS_AND_HRV));
        let bad_month = [
            0x43, 0x26, 0x1A, 0x29, 0x20, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0xCD,
        ];

        assert_eq!(
            error_after(&mut session, replied(&bad_month)),
            Some(Error::InvalidBcd { byte: 0x1A })
        );
    }

    fn spo2_reply() -> Vec<u8> {
        let mut today = [0; SPO2_RECORD_LENGTH];
        today[3..5].copy_from_slice(&[98, 94]);
        let mut three_days_ago = [0; SPO2_RECORD_LENGTH];
        three_days_ago[..3].copy_from_slice(&[3, 97, 92]);
        [
            SPO2_REPLY_HEADER.as_slice(),
            today.as_slice(),
            three_days_ago.as_slice(),
        ]
        .concat()
    }

    fn conversation_events() -> Vec<(String, Event)> {
        let reply = |label: &str, value: &[u8]| (label.to_owned(), replied(value));
        let large_reply = |label: &str, value: &[u8]| {
            let event = Event::Notified {
                characteristic: LARGE_DATA_REPLIES,
                value: value.to_vec(),
            };
            (label.to_owned(), event)
        };
        let mut events = vec![
            (
                "connected".to_owned(),
                Event::Connected {
                    characteristics: RING.to_vec(),
                },
            ),
            ("subscribed".to_owned(), Event::Subscribed(REPLIES)),
            (
                "subscribed".to_owned(),
                Event::Subscribed(LARGE_DATA_REPLIES),
            ),
            ("written".to_owned(), Event::Written(COMMANDS)),
            reply("package length", &PACKAGE_LENGTH),
            reply(
                "clock answered",
                &SET_TIME_REPLY_WITH_TEMPERATURE_STRESS_AND_HRV,
            ),
            reply(
                "steps header",
                &[0x43, 0xF0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x33],
            ),
            reply(
                "steps at 08:00",
                &[
                    0x43, 0x26, 0x11, 0x29, 0x20, 0x00, 0x02, 0xE8, 0x03, 0x64, 0x00, 0x46, 0x00,
                    0x00, 0x00, 0x5A,
                ],
            ),
            reply("live activity", &LIVE_ACTIVITY),
            reply(
                "steps at 08:15",
                &[
                    0x43, 0x26, 0x11, 0x29, 0x21, 0x01, 0x02, 0xF4, 0x01, 0x32, 0x00, 0x23, 0x00,
                    0x00, 0x00, 0x11,
                ],
            ),
            reply(
                "no steps yesterday",
                &[0x43, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x42],
            ),
            large_reply(
                "sleep start",
                &[
                    0xBC, 0x27, 0x13, 0x00, 0x0A, 0x01, 0x02, 0x00, 0x08, 0x64, 0x05, 0xA4, 0x01,
                    0x02, 0x3C, 0x03, 0x1E, 0x02, 0x06, 0x64,
                ],
            ),
            large_reply("sleep end", &[0x05, 0xA4, 0x01, 0x02, 0x0A]),
            reply(
                "heart rate header",
                &[0x15, 0x00, 0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x18],
            ),
            reply(
                "heart rate first slots",
                &[
                    0x15, 0x01, 0x00, 0x6B, 0x0B, 0x6B, 0x48, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x50, 0x8F,
                ],
            ),
            reply(
                "heart rate last slots",
                &[0x15, 0x02, 0x5A, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x71],
            ),
            reply(
                "no heart rate yesterday",
                &[0x15, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x14],
            ),
            large_reply(
                "temperature yesterday",
                &[0xBC, 0x25, 0x04, 0x00, 0xE1, 0xB5, 0x01, 0x1E, 0x00, 0x9A],
            ),
            large_reply(
                "temperature today",
                &[0xBC, 0x25, 0x03, 0x00, 0x78, 0x18, 0x00, 0x1E, 0xA0],
            ),
        ];
        let spo2 = spo2_reply();
        let (spo2_chunks, last_spo2_chunk) = spo2.split_at(spo2.len() - 4);
        events.extend(
            spo2_chunks
                .chunks(20)
                .map(|chunk| large_reply("spo2 chunk", chunk)),
        );
        events.push(large_reply("spo2 end", last_spo2_chunk));
        events.extend([
            reply(
                "stress today header",
                &[
                    0x37, 0x00, 0x02, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x57,
                ],
            ),
            reply(
                "stress today slots",
                &[
                    0x37, 0x01, 0x00, 0x00, 0x00, 0x23, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x65, 0xC0,
                ],
            ),
            reply(
                "stress yesterday header",
                &[
                    0x37, 0x00, 0x03, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x58,
                ],
            ),
            reply(
                "stress yesterday first slots",
                &[
                    0x37, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x39,
                ],
            ),
            reply(
                "stress yesterday last slots",
                &[
                    0x37, 0x02, 0x3C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x75,
                ],
            ),
            reply(
                "hrv today header",
                &[
                    0x39, 0x00, 0x02, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x59,
                ],
            ),
            reply(
                "hrv today slots",
                &[
                    0x39, 0x01, 0x00, 0x30, 0x00, 0xC8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x32,
                ],
            ),
            reply(
                "hrv yesterday header",
                &[
                    0x39, 0x00, 0x03, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x5A,
                ],
            ),
            reply(
                "hrv yesterday first slots",
                &[
                    0x39, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x3B,
                ],
            ),
            reply(
                "hrv yesterday last slots",
                &[
                    0x39, 0x02, 0x41, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x7C,
                ],
            ),
        ]);
        events
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(String, Progress)>, String> {
        let mut session = QcRingSession::new(CONFIG);
        conversation_events()
            .into_iter()
            .map(|(label, event)| {
                session
                    .handle(event)
                    .map(|progress| (label.clone(), progress))
                    .map_err(|error| format!("{label}: {error}"))
            })
            .collect()
    }

    fn session_at(label: &str) -> QcRingSession {
        let mut session = QcRingSession::new(CONFIG);
        for (step_label, event) in conversation_events() {
            let _ = session.handle(event);
            if step_label == label {
                break;
            }
        }
        session
    }

    fn progress_after(label: &str) -> Option<Progress> {
        converse()
            .ok()?
            .into_iter()
            .find(|(event, _)| event == label)
            .map(|(_, progress)| progress)
    }

    fn requests_after(label: &str) -> Option<Vec<Request>> {
        progress_after(label).map(|progress| progress.requests)
    }

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    #[test]
    fn conversation_subscribes_both_channels_then_binds_and_sets_the_clock() {
        assert_eq!(
            requests_after("connected"),
            Some(vec![
                Request::Subscribe(REPLIES),
                Request::Pause {
                    milliseconds: 1_000
                },
                Request::Subscribe(LARGE_DATA_REPLIES),
                command(&BIND_SUCCESS),
                command(&SET_TIME),
            ])
        );
    }

    #[test]
    fn conversation_asks_for_todays_steps_once_the_ring_answers_the_clock() {
        assert_eq!(
            requests_after("clock answered"),
            Some(vec![command(&STEPS_TODAY)])
        );
    }

    #[test]
    fn conversation_asks_for_sleep_on_the_large_data_channel_after_the_steps() {
        assert_eq!(
            requests_after("no steps yesterday"),
            Some(vec![large_data(&SLEEP_REQUEST)])
        );
    }

    #[test]
    fn conversation_asks_for_todays_heart_rate_at_the_ring_time_after_sleep() {
        assert_eq!(
            requests_after("sleep end"),
            Some(vec![command(&HEART_RATE_TODAY)])
        );
    }

    #[test]
    fn conversation_asks_for_yesterdays_heart_rate_a_day_earlier_on_the_ring_clock() {
        assert_eq!(
            requests_after("heart rate last slots"),
            Some(vec![command(&HEART_RATE_YESTERDAY)])
        );
    }

    #[test]
    fn conversation_asks_for_temperature_back_to_yesterday_when_the_ring_has_it() {
        assert_eq!(
            requests_after("no heart rate yesterday"),
            Some(vec![
                large_data(&TEMPERATURE_SINCE_YESTERDAY),
                Request::StartTimer {
                    id: TimerId(5),
                    milliseconds: 5_000
                },
            ])
        );
    }

    #[test]
    fn conversation_moves_on_to_spo2_when_todays_temperature_never_comes() {
        let mut session = session_at("no heart rate yesterday");

        assert_eq!(
            session
                .handle(Event::TimerFired(TimerId(5)))
                .ok()
                .map(|progress| progress.requests),
            requests_after("temperature today")
        );
    }

    #[test]
    fn conversation_ignores_a_timer_started_for_an_earlier_request() {
        let mut session = session_at("no heart rate yesterday");

        assert_eq!(
            session
                .handle(Event::TimerFired(TimerId(4)))
                .ok()
                .map(|progress| progress.requests),
            Some(Vec::new())
        );
    }

    #[test]
    fn conversation_asks_for_spo2_once_todays_temperature_arrives() {
        assert_eq!(
            requests_after("temperature today"),
            Some(vec![large_data(&SPO2_REQUEST)])
        );
    }

    #[test]
    fn conversation_asks_for_todays_stress_after_the_spo2_reply() {
        assert_eq!(
            requests_after("spo2 end"),
            Some(vec![command(&STRESS_TODAY)])
        );
    }

    #[test]
    fn conversation_asks_for_yesterdays_stress_once_todays_arrives() {
        assert_eq!(
            requests_after("stress today slots"),
            Some(vec![command(&STRESS_YESTERDAY)])
        );
    }

    #[test]
    fn conversation_asks_for_todays_hrv_after_yesterdays_stress() {
        assert_eq!(
            requests_after("stress yesterday last slots"),
            Some(vec![command(&HRV_TODAY)])
        );
    }

    #[test]
    fn conversation_asks_for_yesterdays_hrv_once_todays_arrives() {
        assert_eq!(
            requests_after("hrv today slots"),
            Some(vec![command(&HRV_YESTERDAY)])
        );
    }

    #[test]
    fn conversation_finishes_after_yesterdays_hrv() {
        assert_eq!(
            progress_after("hrv yesterday last slots")
                .map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn conversation_waits_for_the_rest_of_each_transfer_and_ignores_other_frames() {
        let quiet = [
            "subscribed",
            "written",
            "package length",
            "steps header",
            "steps at 08:00",
            "live activity",
            "sleep start",
            "heart rate header",
            "heart rate first slots",
            "temperature yesterday",
            "spo2 chunk",
            "stress today header",
            "stress yesterday header",
            "stress yesterday first slots",
            "hrv today header",
            "hrv yesterday header",
            "hrv yesterday first slots",
        ];

        assert_eq!(
            quiet.map(progress_after),
            quiet.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_turns_every_transfer_into_samples_within_the_history_days() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let heart_rate = |bpm| Measurement::HeartRate { bpm };
        let temperature = |deci_celsius| Measurement::SkinTemperature { deci_celsius };

        assert_eq!(
            samples,
            Ok(vec![
                sample(1_795_919_400, 1_795_920_300, Measurement::StepCount(100)),
                sample(
                    1_795_919_400,
                    1_795_920_300,
                    Measurement::ActiveEnergy { joules: 4184 }
                ),
                sample(
                    1_795_919_400,
                    1_795_920_300,
                    Measurement::Distance { meters: 70 }
                ),
                sample(1_795_920_300, 1_795_921_200, Measurement::StepCount(50)),
                sample(
                    1_795_920_300,
                    1_795_921_200,
                    Measurement::ActiveEnergy { joules: 2092 }
                ),
                sample(
                    1_795_920_300,
                    1_795_921_200,
                    Measurement::Distance { meters: 35 }
                ),
                sample(
                    1_795_887_000,
                    1_795_890_600,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    1_795_890_600,
                    1_795_892_400,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(1_795_890_600, 1_795_890_900, heart_rate(72)),
                sample(1_795_893_000, 1_795_893_300, heart_rate(80)),
                sample(1_795_893_300, 1_795_893_600, heart_rate(90)),
                sample(1_795_806_000, 1_795_807_800, temperature(354)),
                sample(1_795_890_600, 1_795_892_400, temperature(360)),
                sample(
                    1_795_894_200,
                    1_795_897_800,
                    Measurement::OxygenSaturation { percent: 98 }
                ),
                sample(
                    1_795_894_200,
                    1_795_896_000,
                    Measurement::Stress { score: 35 }
                ),
                sample(
                    1_795_825_800,
                    1_795_827_600,
                    Measurement::Stress { score: 60 }
                ),
                sample(
                    1_795_890_600,
                    1_795_892_400,
                    Measurement::HeartRateVariability { milliseconds: 48 }
                ),
                sample(
                    1_795_894_200,
                    1_795_896_000,
                    Measurement::HeartRateVariability { milliseconds: 200 }
                ),
                sample(
                    1_795_825_800,
                    1_795_827_600,
                    Measurement::HeartRateVariability { milliseconds: 65 }
                ),
            ])
        );
    }

    fn session_clock() -> UnixSeconds {
        UnixSeconds(1_796_000_000)
    }

    fn live_session(measurement: LiveMeasurement) -> QcRingSession {
        let live = LiveSettings {
            measurement,
            clock: session_clock,
        };
        QcRingSession::live(CONFIG, live).expect("the measurement is streamed")
    }

    /// A live session whose ring has answered the clock, so it has asked for the measurement.
    fn streaming(measurement: LiveMeasurement) -> QcRingSession {
        let mut session = live_session(measurement);
        for event in [
            Event::Connected {
                characteristics: RING.to_vec(),
            },
            replied(&SET_TIME_REPLY_WITH_TEMPERATURE_STRESS_AND_HRV),
        ] {
            session.handle(event).expect("the handshake goes through");
        }
        session
    }

    fn live_reply(command: u8, payload: &[u8]) -> Event {
        replied(&encode_command_frame(command, payload).expect("the payload fits a frame"))
    }

    fn measurement_reply(kind: u8, status: u8, value: u8) -> Event {
        live_reply(0x69, &[kind, status, value])
    }

    fn live_samples(measurement: LiveMeasurement, event: Event) -> Option<Vec<Sample>> {
        let mut session = streaming(measurement);
        session.handle(event).ok().map(|progress| progress.samples)
    }

    fn instant(measurement: Measurement) -> Sample {
        Sample {
            start: session_clock(),
            end: session_clock(),
            measurement,
        }
    }

    const LIVE_ACTIVITY_TOTALS: [u8; 10] =
        [0x12, 0x00, 0x04, 0xD2, 0x00, 0x03, 0xE8, 0x00, 0x03, 0x84];

    #[test]
    fn starts_the_heart_rate_once_the_ring_answers_the_clock() {
        let mut session = live_session(LiveMeasurement::HeartRate);
        let _ = session.handle(Event::Connected {
            characteristics: RING.to_vec(),
        });

        assert_eq!(
            session
                .handle(replied(&SET_TIME_REPLY_WITH_TEMPERATURE_STRESS_AND_HRV))
                .map(|progress| progress.requests)
                .ok(),
            Some(vec![command(&start_measurement_command(
                RingMeasurement::HeartRate
            ))])
        );
    }

    #[test]
    fn dates_a_live_heart_rate_by_the_clock() {
        assert_eq!(
            live_samples(LiveMeasurement::HeartRate, measurement_reply(0x01, 0, 72)),
            Some(vec![instant(Measurement::HeartRate { bpm: 72 })])
        );
    }

    #[test]
    fn skips_a_heart_rate_of_zero() {
        assert_eq!(
            live_samples(LiveMeasurement::HeartRate, measurement_reply(0x01, 0, 0)),
            Some(Vec::new())
        );
    }

    #[test]
    fn gives_a_live_oxygen_saturation() {
        assert_eq!(
            live_samples(
                LiveMeasurement::OxygenSaturation,
                measurement_reply(0x03, 0, 97)
            ),
            Some(vec![instant(Measurement::OxygenSaturation { percent: 97 })])
        );
    }

    #[test]
    fn keeps_a_low_oxygen_saturation() {
        assert_eq!(
            live_samples(
                LiveMeasurement::OxygenSaturation,
                measurement_reply(0x03, 0, 88)
            ),
            Some(vec![instant(Measurement::OxygenSaturation { percent: 88 })])
        );
    }

    #[test]
    fn gives_a_live_stress_score() {
        assert_eq!(
            live_samples(LiveMeasurement::Stress, measurement_reply(0x08, 0, 42)),
            Some(vec![instant(Measurement::Stress { score: 42 })])
        );
    }

    #[test]
    fn skips_a_stress_score_of_zero() {
        assert_eq!(
            live_samples(LiveMeasurement::Stress, measurement_reply(0x08, 0, 0)),
            Some(Vec::new())
        );
    }

    #[test]
    fn gives_no_reading_for_another_measurement_type() {
        assert_eq!(
            live_samples(LiveMeasurement::HeartRate, measurement_reply(0x03, 0, 97)),
            Some(Vec::new())
        );
    }

    #[test]
    fn fails_when_the_ring_reports_a_failed_measurement() {
        let mut session = streaming(LiveMeasurement::HeartRate);

        assert_eq!(
            error_after(&mut session, measurement_reply(0x01, 2, 0)),
            Some(Error::MeasurementFailed {
                kind: 0x01,
                status: 2
            })
        );
    }

    #[test]
    fn stops_with_the_last_value_received() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        let _ = session.handle(measurement_reply(0x01, 0, 72));

        assert_eq!(
            session.stop().map(|progress| progress.requests).ok(),
            Some(vec![command(&stop_measurement_command(
                RingMeasurement::HeartRate,
                72
            ))])
        );
    }

    #[test]
    fn stays_open_until_the_stop_is_written() {
        let stopped = streaming(LiveMeasurement::HeartRate).stop();

        assert_eq!(stopped.map(|progress| progress.finished).ok(), Some(false));
    }

    #[test]
    fn finishes_once_the_stop_is_written() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        session.stop().expect("the stop goes out");

        assert_eq!(
            session
                .handle(Event::Written(COMMANDS))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn stays_open_for_a_reading_that_arrives_after_the_stop() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        session.stop().expect("the stop goes out");

        assert_eq!(
            session
                .handle(measurement_reply(0x01, 0, 72))
                .map(|progress| progress.finished)
                .ok(),
            Some(false)
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_before_streaming() {
        let mut session = live_session(LiveMeasurement::HeartRate);

        assert_eq!(
            session.stop().map(|progress| progress.finished).ok(),
            Some(true)
        );
    }

    #[test]
    fn asks_for_nothing_to_stream_the_activity_totals() {
        let mut session = live_session(LiveMeasurement::Activity);
        let _ = session.handle(Event::Connected {
            characteristics: RING.to_vec(),
        });

        assert_eq!(
            session
                .handle(replied(&SET_TIME_REPLY_WITH_TEMPERATURE_STRESS_AND_HRV))
                .map(|progress| progress.requests)
                .ok(),
            Some(Vec::new())
        );
    }

    #[test]
    fn gives_the_day_totals_from_local_midnight_to_now() {
        let at = |measurement| Sample {
            start: UnixSeconds(1_795_977_000),
            end: session_clock(),
            measurement,
        };

        assert_eq!(
            live_samples(
                LiveMeasurement::Activity,
                live_reply(0x73, &LIVE_ACTIVITY_TOTALS)
            ),
            Some(vec![
                at(Measurement::StepCount(1_234)),
                at(Measurement::Distance { meters: 900 }),
                at(Measurement::ActiveEnergy { joules: 4_184 }),
            ])
        );
    }

    #[test]
    fn gives_no_totals_for_another_notification_type() {
        assert_eq!(
            live_samples(
                LiveMeasurement::Activity,
                live_reply(0x73, &[0x01, 0, 4, 0xD2])
            ),
            Some(Vec::new())
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_while_streaming_the_activity_totals() {
        let stopped = streaming(LiveMeasurement::Activity).stop();

        assert_eq!(stopped.map(|progress| progress.finished).ok(), Some(true));
    }

    #[test]
    fn refuses_a_live_measurement_the_ring_cannot_stream() {
        let live = LiveSettings {
            measurement: LiveMeasurement::Ecg,
            clock: session_clock,
        };

        assert_eq!(
            QcRingSession::live(CONFIG, live).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Ecg))
        );
    }
}
