use super::Error;
use super::commands::{
    LIVE_HEART_RATE, bind_end_request, bind_start_request, check_init_request, decode_init_state,
    decode_live_heart_rate, qr_code_bind_start_request, set_time_command,
};
use super::frame::{Frame, FrameAssembler, decode_frame};
use super::link::{Link, Reply};
use super::sync::{HistorySync, Taken};
use crate::readings::{Measurement, Sample};
use crate::session::{
    Characteristic, Clock, Event, LiveMeasurement, LiveSettings, Progress, Request, SavedState,
    Session, SessionError, UnsupportedMeasurement, Uuid,
};
use crate::time::{LocalDateTime, UtcOffset};

const COMMAND_SERVICE: Uuid = Uuid::short(0x6006);
const NEWER_REMOTE_SERVICE: Uuid = Uuid::short(0x7006);
const COMMANDS: Characteristic = on(COMMAND_SERVICE, 0x8001);
const REPLIES: Characteristic = on(COMMAND_SERVICE, 0x8002);
const REMOTE_WRITES: u16 = 0x8003;
const REMOTE_EVENTS: u16 = 0x8004;
const TRANSPARENT_CHANNEL: Characteristic = on(COMMAND_SERVICE, 0x8005);
const HEART_RATE_MEASUREMENT: Characteristic = on(Uuid::short(0x180D), 0x2A37);
const OTA_CONTROL_POINT: Characteristic = on(Uuid::short(0x1530), 0x1531);
/// The standard Heart Rate Measurement carries the live rate in byte 1; the flags in byte 0 are not read.
const STANDARD_HEART_RATE_OFFSET: usize = 1;
/// No watch reports a rate of 0 as a reading, and the facts give no range for the live frames.
const NO_HEART_RATE: u8 = 0;
/// 7006 takes the remote pair over from 6006 when it has 8003.
const REMOTE_SERVICES: [Uuid; 2] = [NEWER_REMOTE_SERVICE, COMMAND_SERVICE];
const SAVED_STATE_VERSION: u8 = 1;
const SAVED_BOUND: u8 = 1;

/// Whether this phone has bound the watch before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    /// The first connect after pairing sends a QR-code bind, then a normal bind, each closed by a bind end.
    Unbound,
    /// Later connects only check that the watch still holds the bind.
    Bound,
}

impl Pairing {
    /// The bytes the app keeps after a bind; nothing to keep before one.
    pub fn to_saved_state(self) -> Option<SavedState> {
        match self {
            Pairing::Unbound => None,
            Pairing::Bound => Some(SavedState(vec![SAVED_STATE_VERSION, SAVED_BOUND])),
        }
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        match state.0.as_slice() {
            [SAVED_STATE_VERSION, SAVED_BOUND] => Ok(Pairing::Bound),
            _ => Err(Error::InvalidSavedState),
        }
    }
}

/// What the phone knows before it connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, sent with the clock.
    pub offset: UtcOffset,
    pub pairing: Pairing,
}

/// One Appscomm sync: subscribe, bind or check the bind, set the clock, then read the history, or listen for the
/// live heart rate the watch sends until stopped.
pub struct AppscommSession {
    config: SessionConfig,
    purpose: Purpose,
    replies: FrameAssembler,
    step: Step,
    pairing: Pairing,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(Clock),
}

/// The bind commands still to send after the one in flight.
type BindRequests = std::vec::IntoIter<Vec<u8>>;

enum Step {
    AwaitingServices,
    Binding(Link, BindRequests),
    CheckingBind(Link),
    SettingClock(Link),
    Syncing(Link, HistorySync),
    Streaming(Clock),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl AppscommSession {
    pub fn new(config: SessionConfig) -> Self {
        AppscommSession {
            config,
            purpose: Purpose::History,
            replies: FrameAssembler::default(),
            step: Step::AwaitingServices,
            pairing: config.pairing,
        }
    }

    /// Listens for the heart rate the watch sends on the standard service and on 8004; the facts name no start
    /// or stop command for it.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        match live.measurement {
            LiveMeasurement::HeartRate => Ok(AppscommSession {
                purpose: Purpose::Live(live.clock),
                ..Self::new(config)
            }),
            unsupported => Err(UnsupportedMeasurement(unsupported)),
        }
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (
                Step::Streaming(clock),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) => Ok((
                Step::Streaming(clock),
                live_heart_rate(clock, characteristic, &value),
            )),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                self.connect(&characteristics)
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if characteristic == REPLIES => self.join_chunk(step, &value),
            (step, _) => unchanged(step),
        }
    }

    fn connect(&mut self, characteristics: &[Characteristic]) -> Advance {
        for characteristic in [COMMANDS, REPLIES] {
            require(characteristics, characteristic)?;
        }
        let subscriptions = subscriptions(characteristics);
        let (step, progress) = self.open(Link::new(COMMANDS, REPLIES))?;
        let requests = subscriptions.into_iter().chain(progress.requests).collect();
        Ok((step, requesting(requests)))
    }

    fn open(&mut self, mut link: Link) -> Advance {
        match self.config.pairing {
            Pairing::Unbound => self.bind_next(link, bind_requests().into_iter()),
            Pairing::Bound => {
                let requests = link.request(&check_init_request());
                Ok((Step::CheckingBind(link), requesting(requests)))
            }
        }
    }

    /// A chunk that does not complete a frame, or cannot start one, is nothing a step waits for.
    fn join_chunk(&mut self, step: Step, chunk: &[u8]) -> Advance {
        match self.replies.push(chunk) {
            Ok(Some(frame)) => self.take_frame(step, &frame),
            Ok(None) | Err(_) => unchanged(step),
        }
    }

    fn take_frame(&mut self, step: Step, frame: &Frame) -> Advance {
        let Some(link) = step.link() else {
            return unchanged(step);
        };
        match link.reply(frame)? {
            Some(reply) => self.answered(step, reply),
            None => unchanged(step),
        }
    }

    fn answered(&mut self, step: Step, reply: Reply) -> Advance {
        match (step, reply) {
            (Step::Binding(link, rest), Reply::Acknowledged) => self.bind_next(link, rest),
            (Step::CheckingBind(link), Reply::Data(init_state)) => {
                self.checked_bind(link, init_state)
            }
            (Step::SettingClock(link), Reply::Acknowledged) => match self.purpose {
                Purpose::History => request_history(link, HistorySync::new(), Vec::new()),
                Purpose::Live(clock) => Ok((Step::Streaming(clock), Progress::default())),
            },
            (Step::Syncing(link, history), reply) => take_history_reply(link, history, reply),
            (step, _) => unchanged(step),
        }
    }

    /// The vendor factory-resets a watch that lost its bind; the session leaves that to the user.
    fn checked_bind(&self, link: Link, init_state: &[u8]) -> Advance {
        if decode_init_state(init_state)? {
            self.set_clock(link)
        } else {
            Err(Error::WatchNotBound.into())
        }
    }

    /// Each bind command goes out once the watch acknowledges the one before it.
    fn bind_next(&mut self, mut link: Link, mut rest: BindRequests) -> Advance {
        match rest.next() {
            Some(frame) => {
                let requests = link.request(&frame);
                Ok((Step::Binding(link, rest), requesting(requests)))
            }
            None => {
                self.pairing = Pairing::Bound;
                self.set_clock(link)
            }
        }
    }

    fn set_clock(&self, mut link: Link) -> Advance {
        let set_time = set_time_command(self.config.now, self.config.offset)?;
        let requests = link.request(&set_time);
        Ok((Step::SettingClock(link), requesting(requests)))
    }
}

impl Session for AppscommSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    fn saved_state(&self) -> Option<SavedState> {
        self.pairing.to_saved_state()
    }
}

impl Step {
    fn link(&self) -> Option<&Link> {
        match self {
            Step::Binding(link, _)
            | Step::CheckingBind(link)
            | Step::SettingClock(link)
            | Step::Syncing(link, _) => Some(link),
            Step::AwaitingServices | Step::Streaming(_) | Step::Finished => None,
        }
    }
}

/// A rate arrives on the standard service or as the e2 frame on 8004, dated when it is heard.
fn live_heart_rate(clock: Clock, characteristic: Characteristic, value: &[u8]) -> Progress {
    let beats_per_minute = match characteristic {
        HEART_RATE_MEASUREMENT => value.get(STANDARD_HEART_RATE_OFFSET).copied(),
        remote if remote.uuid == Uuid::short(REMOTE_EVENTS) => frame_heart_rate(value),
        _ => None,
    };
    let now = clock();
    let samples = beats_per_minute
        .filter(|bpm| *bpm != NO_HEART_RATE)
        .map(|bpm| Sample {
            start: now,
            end: now,
            measurement: Measurement::HeartRate { bpm },
        })
        .into_iter()
        .collect();
    sampling(samples)
}

fn frame_heart_rate(value: &[u8]) -> Option<u8> {
    let frame = decode_frame(value).ok()?;
    if frame.command != LIVE_HEART_RATE {
        return None;
    }
    decode_live_heart_rate(&frame.payload).ok()
}

fn take_history_reply(link: Link, mut history: HistorySync, reply: Reply) -> Advance {
    match history.take(reply)? {
        Some(Taken::Waiting(samples)) => Ok((Step::Syncing(link, history), sampling(samples))),
        Some(Taken::Answered(samples)) => request_history(link, history, samples),
        None => unchanged(Step::Syncing(link, history)),
    }
}

/// Sends the history's next request, or finishes once it has none.
fn request_history(mut link: Link, history: HistorySync, samples: Vec<Sample>) -> Advance {
    let Some(frame) = history.request() else {
        return Ok((
            Step::Finished,
            Progress {
                samples,
                finished: true,
                ..Progress::default()
            },
        ));
    };
    let requests = link.request(&frame);
    let progress = Progress {
        requests,
        samples,
        ..Progress::default()
    };
    Ok((Step::Syncing(link, history), progress))
}

fn bind_requests() -> Vec<Vec<u8>> {
    vec![
        qr_code_bind_start_request(),
        bind_end_request(),
        bind_start_request(),
        bind_end_request(),
    ]
}

/// The vendor's order: replies, remote events, heart rate, the transparent channel, then OTA.
fn subscriptions(characteristics: &[Characteristic]) -> Vec<Request> {
    [
        Some(REPLIES),
        remote_events(characteristics),
        Some(HEART_RATE_MEASUREMENT),
        transparent_channel(characteristics),
        Some(OTA_CONTROL_POINT),
    ]
    .into_iter()
    .flatten()
    .filter(|characteristic| characteristics.contains(characteristic))
    .map(Request::Subscribe)
    .collect()
}

fn remote_events(characteristics: &[Characteristic]) -> Option<Characteristic> {
    REMOTE_SERVICES
        .into_iter()
        .find(|service| characteristics.contains(&on(*service, REMOTE_WRITES)))
        .map(|service| on(service, REMOTE_EVENTS))
}

/// 6006 carries 8005 only for watches whose remote pair is not on 6006.
fn transparent_channel(characteristics: &[Characteristic]) -> Option<Characteristic> {
    let remote_pair_on_command_service =
        characteristics.contains(&on(COMMAND_SERVICE, REMOTE_WRITES));
    if remote_pair_on_command_service {
        None
    } else {
        Some(TRANSPARENT_CHANNEL)
    }
}

const fn on(service: Uuid, short_uuid: u16) -> Characteristic {
    Characteristic {
        service,
        uuid: Uuid::short(short_uuid),
    }
}

fn require(characteristics: &[Characteristic], wanted: Characteristic) -> Result<(), Error> {
    characteristics
        .contains(&wanted)
        .then_some(())
        .ok_or(Error::MissingCharacteristic { uuid: wanted.uuid })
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

fn sampling(samples: Vec<Sample>) -> Progress {
    Progress {
        samples,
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
    use crate::appscomm::AckStatus;
    use crate::readings::{Measurement, SleepStage};
    use crate::time::UnixSeconds;

    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const NEW_WATCH: SessionConfig = SessionConfig {
        now: NOVEMBER_29_2026_10_AM,
        offset: UtcOffset { minutes: 330 },
        pairing: Pairing::Unbound,
    };
    const BOUND_WATCH: SessionConfig = SessionConfig {
        pairing: Pairing::Bound,
        ..NEW_WATCH
    };
    const REMOTE_WRITES_6006: Characteristic = on(COMMAND_SERVICE, 0x8003);
    const REMOTE_EVENTS_6006: Characteristic = on(COMMAND_SERVICE, 0x8004);
    const REMOTE_WRITES_7006: Characteristic = on(NEWER_REMOTE_SERVICE, 0x8003);
    const REMOTE_EVENTS_7006: Characteristic = on(NEWER_REMOTE_SERVICE, 0x8004);
    const CHECK_INIT: [u8; 7] = [0x6F, 0x94, 0x70, 0x01, 0x00, 0x00, 0x8F];
    const QR_BIND_START: [u8; 7] = [0x6F, 0x93, 0x71, 0x01, 0x00, 0x02, 0x8F];
    const BIND_START: [u8; 7] = [0x6F, 0x93, 0x71, 0x01, 0x00, 0x01, 0x8F];
    const BIND_END: [u8; 7] = [0x6F, 0x94, 0x71, 0x01, 0x00, 0x01, 0x8F];
    const SET_TIME_10_AM_INDIA: [u8; 18] = [
        0x6F, 0x04, 0x71, 0x0C, 0x00, 0xEA, 0x07, 0x0B, 0x1D, 0x0A, 0x00, 0x00, 0x00, 0x01, 0x01,
        0x05, 0x1E, 0x8F,
    ];
    const BIND_START_ACKED: [u8; 8] = [0x6F, 0x01, 0x81, 0x02, 0x00, 0x93, 0x00, 0x8F];
    const BIND_START_FAILED: [u8; 8] = [0x6F, 0x01, 0x81, 0x02, 0x00, 0x93, 0x01, 0x8F];
    const BIND_END_ACKED: [u8; 8] = [0x6F, 0x01, 0x81, 0x02, 0x00, 0x94, 0x00, 0x8F];
    const INITIALISED: [u8; 7] = [0x6F, 0x94, 0x80, 0x01, 0x00, 0x01, 0x8F];
    const NOT_INITIALISED: [u8; 7] = [0x6F, 0x94, 0x80, 0x01, 0x00, 0x00, 0x8F];
    const COUNTS_REQUEST: [u8; 7] = [0x6F, 0x52, 0x70, 0x01, 0x00, 0x00, 0x8F];
    const SPORT_REQUEST: [u8; 8] = [0x6F, 0x54, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F];
    const HEART_RATE_COUNT_REQUEST: [u8; 7] = [0x6F, 0x59, 0x70, 0x01, 0x00, 0x00, 0x8F];
    const VISION_HEART_RATES_REQUEST: [u8; 8] = [0x6F, 0x5B, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F];
    const DELETE_HEART_RATES_REQUEST: [u8; 7] = [0x6F, 0x5A, 0x71, 0x01, 0x00, 0x00, 0x8F];
    const STRESS_REQUEST: [u8; 8] = [0x6F, 0x5F, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F];
    const DELETE_STRESS_REQUEST: [u8; 7] = [0x6F, 0x5A, 0x71, 0x01, 0x00, 0x01, 0x8F];
    const VISION_SLEEP_REQUEST: [u8; 8] = [0x6F, 0x56, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F];
    const COUNTS: [u8; 16] = [
        0x6F, 0x52, 0x80, 0x0A, 0x00, 0x02, 0x00, 0x03, 0x00, 0x02, 0x00, 0x01, 0x00, 0x00, 0x00,
        0x8F,
    ];
    const FIRST_SPORT_RECORD: [u8; 24] = [
        0x6F, 0x54, 0x80, 0x12, 0x00, 0x01, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0xD2, 0x04, 0x00, 0x00,
        0xC0, 0xDA, 0x00, 0x00, 0x7A, 0x03, 0x00, 0x00, 0x8F,
    ];
    const LAST_SPORT_RECORD: [u8; 24] = [
        0x6F, 0x54, 0x80, 0x12, 0x00, 0x02, 0x00, 0x90, 0xE9, 0x0B, 0x6B, 0x37, 0x02, 0x00, 0x00,
        0x08, 0x52, 0x00, 0x00, 0x90, 0x01, 0x00, 0x00, 0x8F,
    ];
    const VISION_HEART_RATE_COUNTS: [u8; 10] =
        [0x6F, 0x59, 0x80, 0x04, 0x00, 0x02, 0x00, 0x01, 0x00, 0x8F];
    const FIRST_HEART_RATE: [u8; 13] = [
        0x6F, 0x5B, 0x80, 0x07, 0x00, 0x01, 0x00, 0xAC, 0xDC, 0x0B, 0x6B, 0x48, 0x8F,
    ];
    const LAST_HEART_RATE: [u8; 13] = [
        0x6F, 0x5B, 0x80, 0x07, 0x00, 0x02, 0x00, 0xD8, 0xDD, 0x0B, 0x6B, 0x4B, 0x8F,
    ];
    const DELETE_ACKED: [u8; 8] = [0x6F, 0x01, 0x81, 0x02, 0x00, 0x5A, 0x00, 0x8F];
    const STRESS_RECORD: [u8; 17] = [
        0x6F, 0x5F, 0x80, 0x0B, 0x00, 0x01, 0x00, 0x04, 0xDF, 0x0B, 0x6B, 0x2C, 0x01, 0x2D, 0x00,
        0x61, 0x8F,
    ];
    const SLEEP_START: [u8; 16] = [
        0x6F, 0x56, 0x80, 0x0A, 0x00, 0x01, 0x00, 0xA0, 0x16, 0x0B, 0x6B, 0x10, 0x00, 0x00, 0x00,
        0x8F,
    ];
    const DEEP_SLEEP: [u8; 16] = [
        0x6F, 0x56, 0x80, 0x0A, 0x00, 0x02, 0x00, 0x24, 0x1A, 0x0B, 0x6B, 0x00, 0x00, 0x00, 0x00,
        0x8F,
    ];
    const SLEEP_END: [u8; 16] = [
        0x6F, 0x56, 0x80, 0x0A, 0x00, 0x03, 0x00, 0x8C, 0x75, 0x0B, 0x6B, 0x11, 0x00, 0x00, 0x00,
        0x8F,
    ];

    fn notified(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: REPLIES,
            value: value.to_vec(),
        }
    }

    fn command(value: &[u8]) -> Vec<Request> {
        vec![
            Request::Write {
                characteristic: COMMANDS,
                value: value.to_vec(),
                with_response: true,
            },
            Request::Write {
                characteristic: REPLIES,
                value: vec![0x03],
                with_response: true,
            },
        ]
    }

    fn subscribed_requests(characteristics: Vec<Characteristic>) -> Option<Vec<Request>> {
        let progress =
            AppscommSession::new(BOUND_WATCH).handle(Event::Connected { characteristics });
        progress.ok().map(|progress| {
            progress
                .requests
                .into_iter()
                .filter(|request| matches!(request, Request::Subscribe(_)))
                .collect()
        })
    }

    fn connected_session(config: SessionConfig) -> AppscommSession {
        let mut session = AppscommSession::new(config);
        let _ = session.handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES],
        });
        session
    }

    fn requests_after(session: &mut AppscommSession, value: &[u8]) -> Option<Vec<Request>> {
        session
            .handle(notified(value))
            .ok()
            .map(|progress| progress.requests)
    }

    fn appscomm_error(result: Result<Progress, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_watch_without_the_8001_command_characteristic() {
        let result = AppscommSession::new(NEW_WATCH).handle(Event::Connected {
            characteristics: vec![REPLIES],
        });

        assert_eq!(
            appscomm_error(result),
            Some(Error::MissingCharacteristic {
                uuid: COMMANDS.uuid
            })
        );
    }

    #[test]
    fn subscribes_in_the_vendor_order_with_the_remote_pair_on_6006() {
        let characteristics = vec![
            OTA_CONTROL_POINT,
            HEART_RATE_MEASUREMENT,
            REMOTE_EVENTS_6006,
            REMOTE_WRITES_6006,
            TRANSPARENT_CHANNEL,
            COMMANDS,
            REPLIES,
        ];

        assert_eq!(
            subscribed_requests(characteristics),
            Some(vec![
                Request::Subscribe(REPLIES),
                Request::Subscribe(REMOTE_EVENTS_6006),
                Request::Subscribe(HEART_RATE_MEASUREMENT),
                Request::Subscribe(OTA_CONTROL_POINT),
            ])
        );
    }

    #[test]
    fn subscribes_the_7006_remote_events_and_the_transparent_channel_on_a_newer_watch() {
        let characteristics = vec![
            COMMANDS,
            REPLIES,
            TRANSPARENT_CHANNEL,
            REMOTE_WRITES_7006,
            REMOTE_EVENTS_7006,
        ];

        assert_eq!(
            subscribed_requests(characteristics),
            Some(vec![
                Request::Subscribe(REPLIES),
                Request::Subscribe(REMOTE_EVENTS_7006),
                Request::Subscribe(TRANSPARENT_CHANNEL),
            ])
        );
    }

    #[test]
    fn checks_the_bind_of_a_bound_watch_once_subscribed() {
        let progress = AppscommSession::new(BOUND_WATCH).handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES],
        });

        assert_eq!(
            progress.ok().map(|progress| progress.requests),
            Some([vec![Request::Subscribe(REPLIES)], command(&CHECK_INIT)].concat())
        );
    }

    #[test]
    fn sets_the_clock_once_the_watch_reports_it_is_initialised() {
        let mut session = connected_session(BOUND_WATCH);

        assert_eq!(
            requests_after(&mut session, &INITIALISED),
            Some(command(&SET_TIME_10_AM_INDIA))
        );
    }

    #[test]
    fn fails_when_the_watch_no_longer_holds_the_bind() {
        let mut session = connected_session(BOUND_WATCH);

        assert_eq!(
            appscomm_error(session.handle(notified(&NOT_INITIALISED))),
            Some(Error::WatchNotBound)
        );
    }

    #[test]
    fn rejects_an_empty_init_state() {
        let mut session = connected_session(BOUND_WATCH);

        assert_eq!(
            appscomm_error(session.handle(notified(&[0x6F, 0x94, 0x80, 0x00, 0x00, 0x8F]))),
            Some(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_a_bind_start() {
        let mut session = connected_session(NEW_WATCH);

        assert_eq!(
            appscomm_error(session.handle(notified(&BIND_START_FAILED))),
            Some(Error::CommandFailed {
                command: 0x93,
                status: AckStatus::Failed
            })
        );
    }

    #[test]
    fn saves_the_bind_once_the_watch_acknowledges_the_last_bind_end() {
        let mut session = connected_session(NEW_WATCH);
        for reply in [
            BIND_START_ACKED,
            BIND_END_ACKED,
            BIND_START_ACKED,
            BIND_END_ACKED,
        ] {
            let _ = session.handle(notified(&reply));
        }

        assert_eq!(session.saved_state(), Pairing::Bound.to_saved_state());
    }

    #[test]
    fn keeps_a_new_watch_unbound_until_the_last_bind_end() {
        let mut session = connected_session(NEW_WATCH);
        for reply in [BIND_START_ACKED, BIND_END_ACKED, BIND_START_ACKED] {
            let _ = session.handle(notified(&reply));
        }

        assert_eq!(session.saved_state(), None);
    }

    #[test]
    fn keeps_nothing_for_an_unbound_watch() {
        assert_eq!(Pairing::Unbound.to_saved_state(), None);
    }

    #[test]
    fn reads_back_a_saved_bind() {
        let saved = Pairing::Bound.to_saved_state();

        assert_eq!(
            saved.map(|state| Pairing::from_saved_state(&state)),
            Some(Ok(Pairing::Bound))
        );
    }

    #[test]
    fn rejects_a_saved_state_of_another_version() {
        assert_eq!(
            Pairing::from_saved_state(&SavedState(vec![0x02, 0x01])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn ignores_a_stray_chunk_while_checking_the_bind() {
        let mut session = connected_session(BOUND_WATCH);

        assert_eq!(
            session.handle(notified(&[0x01, 0x02])).ok(),
            Some(Progress::default())
        );
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        let reply = |label, value: &[u8]| (label, notified(value));
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![
                        COMMANDS,
                        REPLIES,
                        REMOTE_WRITES_6006,
                        REMOTE_EVENTS_6006,
                        HEART_RATE_MEASUREMENT,
                    ],
                },
            ),
            ("subscribed", Event::Subscribed(REPLIES)),
            ("subscribed", Event::Subscribed(REMOTE_EVENTS_6006)),
            ("subscribed", Event::Subscribed(HEART_RATE_MEASUREMENT)),
            ("written", Event::Written(COMMANDS)),
            ("written", Event::Written(REPLIES)),
            (
                "live heart rate on 8004",
                Event::Notified {
                    characteristic: REMOTE_EVENTS_6006,
                    value: vec![0x6F, 0xE2, 0x80, 0x01, 0x00, 0x48, 0x8F],
                },
            ),
            reply("qr bind started", &BIND_START_ACKED),
            reply(
                "battery reply nobody asked for",
                &[0x6F, 0x08, 0x80, 0x01, 0x00, 0x57, 0x8F],
            ),
            reply("qr bind ended", &BIND_END_ACKED),
            reply("bind started", &BIND_START_ACKED),
            reply("bind ended", &BIND_END_ACKED),
            reply("clock ack, first chunk", &[0x6F, 0x01, 0x81]),
            reply("clock set", &[0x02, 0x00, 0x04, 0x00, 0x8F]),
            reply("counts", &COUNTS),
            reply("first sport record, first chunk", &FIRST_SPORT_RECORD[..20]),
            reply("first sport record", &FIRST_SPORT_RECORD[20..]),
            (
                "live heart rate during the history",
                Event::Notified {
                    characteristic: REMOTE_EVENTS_6006,
                    value: vec![0x6F, 0xE2, 0x80, 0x01, 0x00, 0x4E, 0x8F],
                },
            ),
            reply("last sport record", &LAST_SPORT_RECORD),
            reply("heart rate counts", &VISION_HEART_RATE_COUNTS),
            reply("first heart rate", &FIRST_HEART_RATE),
            reply("last heart rate", &LAST_HEART_RATE),
            reply("heart rates deleted", &DELETE_ACKED),
            reply("stress record", &STRESS_RECORD),
            reply("stress deleted", &DELETE_ACKED),
            reply("sleep start", &SLEEP_START),
            reply("deep sleep", &DEEP_SLEEP),
            reply("sleep end", &SLEEP_END),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = AppscommSession::new(NEW_WATCH);
        conversation_events()
            .into_iter()
            .map(|(label, event)| {
                session
                    .handle(event)
                    .map(|progress| (label, progress))
                    .map_err(|error| format!("{label}: {error}"))
            })
            .collect()
    }

    fn progress_after(label: &str) -> Option<Progress> {
        converse()
            .ok()?
            .into_iter()
            .find(|(event, _)| *event == label)
            .map(|(_, progress)| progress)
    }

    #[test]
    fn conversation_subscribes_then_starts_the_qr_code_bind() {
        assert_eq!(
            progress_after("connected").map(|progress| progress.requests),
            Some(
                [
                    vec![
                        Request::Subscribe(REPLIES),
                        Request::Subscribe(REMOTE_EVENTS_6006),
                        Request::Subscribe(HEART_RATE_MEASUREMENT),
                    ],
                    command(&QR_BIND_START),
                ]
                .concat()
            )
        );
    }

    #[test]
    fn conversation_sends_each_bind_command_once_the_last_is_acknowledged() {
        let labels = ["qr bind started", "qr bind ended", "bind started"];

        assert_eq!(
            labels.map(|label| progress_after(label).map(|progress| progress.requests)),
            [
                Some(command(&BIND_END)),
                Some(command(&BIND_START)),
                Some(command(&BIND_END)),
            ]
        );
    }

    #[test]
    fn conversation_sets_the_clock_once_the_bind_ends() {
        assert_eq!(
            progress_after("bind ended").map(|progress| progress.requests),
            Some(command(&SET_TIME_10_AM_INDIA))
        );
    }

    #[test]
    fn conversation_ignores_what_no_step_waits_for() {
        let ignored = [
            "subscribed",
            "written",
            "live heart rate on 8004",
            "battery reply nobody asked for",
            "clock ack, first chunk",
            "first sport record, first chunk",
            "live heart rate during the history",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_reads_the_record_counts_once_the_clock_is_set() {
        assert_eq!(
            progress_after("clock set").map(|progress| progress.requests),
            Some(command(&COUNTS_REQUEST))
        );
    }

    #[test]
    fn conversation_asks_the_next_history_once_each_read_is_answered() {
        let labels = [
            "counts",
            "first sport record",
            "last sport record",
            "heart rate counts",
            "last heart rate",
            "heart rates deleted",
            "stress record",
            "stress deleted",
            "deep sleep",
        ];

        assert_eq!(
            labels.map(|label| progress_after(label).map(|progress| progress.requests)),
            [
                Some(command(&SPORT_REQUEST)),
                Some(Vec::new()),
                Some(command(&HEART_RATE_COUNT_REQUEST)),
                Some(command(&VISION_HEART_RATES_REQUEST)),
                Some(command(&DELETE_HEART_RATES_REQUEST)),
                Some(command(&STRESS_REQUEST)),
                Some(command(&DELETE_STRESS_REQUEST)),
                Some(command(&VISION_SLEEP_REQUEST)),
                Some(Vec::new()),
            ]
        );
    }

    #[test]
    fn conversation_finishes_with_the_last_sleep_record() {
        assert_eq!(
            progress_after("sleep end").map(|progress| progress.finished),
            Some(true)
        );
    }

    #[test]
    fn conversation_turns_every_history_record_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<Sample>>()
        });
        let at = |seconds, measurement| Sample {
            start: UnixSeconds(seconds),
            end: UnixSeconds(seconds),
            measurement,
        };

        assert_eq!(
            samples,
            Ok(vec![
                at(1_795_939_200, Measurement::StepCount(1_234)),
                at(1_795_939_200, Measurement::Distance { meters: 890 }),
                at(1_795_939_200, Measurement::ActiveEnergy { joules: 234304 }),
                at(1_795_942_800, Measurement::StepCount(567)),
                at(1_795_942_800, Measurement::Distance { meters: 400 }),
                at(1_795_942_800, Measurement::ActiveEnergy { joules: 87864 }),
                at(1_795_939_500, Measurement::HeartRate { bpm: 72 }),
                at(1_795_939_800, Measurement::HeartRate { bpm: 75 }),
                at(1_795_940_100, Measurement::Stress { score: 45 }),
                at(1_795_940_100, Measurement::OxygenSaturation { percent: 97 }),
                Sample {
                    start: UnixSeconds(1_795_889_700),
                    end: UnixSeconds(1_795_913_100),
                    measurement: Measurement::Sleep(SleepStage::Deep),
                },
            ])
        );
    }

    const CLOCK_ACKED: [u8; 8] = [0x6F, 0x01, 0x81, 0x02, 0x00, 0x04, 0x00, 0x8F];
    const LIVE_RATE_FRAME: [u8; 7] = [0x6F, 0xE2, 0x80, 0x01, 0x00, 0x48, 0x8F];
    const BATTERY_FRAME: [u8; 7] = [0x6F, 0x08, 0x80, 0x01, 0x00, 0x57, 0x8F];
    const ZERO_RATE_FRAME: [u8; 7] = [0x6F, 0xE2, 0x80, 0x01, 0x00, 0x00, 0x8F];
    const SESSION_NOW: UnixSeconds = UnixSeconds(1_796_000_000);

    fn session_clock() -> UnixSeconds {
        SESSION_NOW
    }

    fn live_settings(measurement: LiveMeasurement) -> LiveSettings {
        LiveSettings {
            measurement,
            clock: session_clock,
        }
    }

    fn live_session() -> AppscommSession {
        AppscommSession::live(BOUND_WATCH, live_settings(LiveMeasurement::HeartRate))
            .expect("heart rate streams")
    }

    /// A live session of a bound watch whose bind check and clock are done.
    fn listening_session() -> AppscommSession {
        let mut session = live_session();
        let _ = session.handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES, REMOTE_WRITES_6006, REMOTE_EVENTS_6006],
        });
        let _ = session.handle(notified(&INITIALISED));
        let _ = session.handle(notified(&CLOCK_ACKED));
        session
    }

    fn heard(
        session: &mut AppscommSession,
        characteristic: Characteristic,
        value: &[u8],
    ) -> Vec<Sample> {
        session
            .handle(Event::Notified {
                characteristic,
                value: value.to_vec(),
            })
            .map(|progress| progress.samples)
            .unwrap_or_default()
    }

    fn live_heart_rate_now(bpm: u8) -> Sample {
        Sample {
            start: SESSION_NOW,
            end: SESSION_NOW,
            measurement: Measurement::HeartRate { bpm },
        }
    }

    #[test]
    fn dates_a_standard_heart_rate_by_the_clock() {
        let mut session = listening_session();

        assert_eq!(
            heard(&mut session, HEART_RATE_MEASUREMENT, &[0x00, 72]),
            vec![live_heart_rate_now(72)]
        );
    }

    #[test]
    fn dates_the_e2_frame_on_8004_by_the_clock() {
        let mut session = listening_session();

        assert_eq!(
            heard(&mut session, REMOTE_EVENTS_6006, &LIVE_RATE_FRAME),
            vec![live_heart_rate_now(72)]
        );
    }

    #[test]
    fn skips_a_standard_rate_of_zero() {
        let mut session = listening_session();

        assert_eq!(
            heard(&mut session, HEART_RATE_MEASUREMENT, &[0x00, 0]),
            Vec::new()
        );
    }

    #[test]
    fn skips_an_e2_frame_with_a_rate_of_zero() {
        let mut session = listening_session();

        assert_eq!(
            heard(&mut session, REMOTE_EVENTS_6006, &ZERO_RATE_FRAME),
            Vec::new()
        );
    }

    #[test]
    fn skips_a_frame_on_8004_that_is_not_the_live_rate() {
        let mut session = listening_session();

        assert_eq!(
            heard(&mut session, REMOTE_EVENTS_6006, &BATTERY_FRAME),
            Vec::new()
        );
    }

    #[test]
    fn skips_a_standard_notification_without_a_rate_byte() {
        let mut session = listening_session();

        assert_eq!(
            heard(&mut session, HEART_RATE_MEASUREMENT, &[0x00]),
            Vec::new()
        );
    }

    #[test]
    fn hears_no_rate_before_the_clock_is_set() {
        let mut session = live_session();
        let _ = session.handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES, REMOTE_EVENTS_6006],
        });

        assert_eq!(
            heard(&mut session, HEART_RATE_MEASUREMENT, &[0x00, 72]),
            Vec::new()
        );
    }

    #[test]
    fn reads_no_history_once_the_live_clock_is_set() {
        let mut session = live_session();
        let _ = session.handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES],
        });
        let _ = session.handle(notified(&INITIALISED));

        assert_eq!(requests_after(&mut session, &CLOCK_ACKED), Some(Vec::new()));
    }

    #[test]
    fn keeps_listening_until_stopped() {
        let mut session = listening_session();
        let _ = heard(&mut session, HEART_RATE_MEASUREMENT, &[0x00, 72]);

        assert_eq!(
            session
                .handle(notified(&[0x01]))
                .map(|progress| progress.finished)
                .ok(),
            Some(false)
        );
    }

    #[test]
    fn refuses_a_live_measurement_the_facts_do_not_stream() {
        assert_eq!(
            AppscommSession::live(
                BOUND_WATCH,
                live_settings(LiveMeasurement::OxygenSaturation)
            )
            .err(),
            Some(UnsupportedMeasurement(LiveMeasurement::OxygenSaturation))
        );
    }
}
