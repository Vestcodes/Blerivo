use super::Error;
use super::commands::{
    BindingState, HourSystem, bind_request, check_features_reply, decode_respond,
    decode_watch_info, features_request, set_time_request, watch_info_request,
};
use super::events::{WatchEvent, decode_event};
use super::frame::Frame;
use super::history::history_ack;
use super::link::{COMMANDS, Channel, EVENTS, HISTORY, Link, OTA_CONTROL};
use super::live::LiveChannel;
use super::sync::HistorySync;
use crate::session::{
    Characteristic, Clock, Event, LiveSettings, Progress, Request, Session, SessionError,
    UnsupportedMeasurement,
};
use crate::time::{LocalDateTime, UtcOffset};

const REQUIRED_CHARACTERISTICS: [Characteristic; 3] = [COMMANDS, EVENTS, HISTORY];
const SUBSCRIPTION_ORDER: [Characteristic; 4] = [COMMANDS, EVENTS, HISTORY, OTA_CONTROL];
const REQUESTED_MTU: u16 = 128;
/// The vendor app reports the watch connected 3 s after asking for the MTU, then sets the clock.
const SETTLE_AFTER_MTU_REQUEST_MS: u32 = 3_000;

/// What the phone knows before it connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now.
    pub offset: UtcOffset,
    /// The clock style the watch shows.
    pub hour_system: HourSystem,
    /// The watch's Bluetooth address as written, most significant byte first; an unbound watch is bound with it.
    pub bluetooth_address: [u8; 6],
}

/// One EastApex session: set the clock, read the features and watch info, bind an unbound watch, then ack and
/// take the upload until the watch reports its end, or stream one live vital until stopped.
pub struct EastApexSession {
    config: SessionConfig,
    purpose: Purpose,
    link: Link,
    step: Step,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveStream),
}

/// A live vital, and the clock that dates its readings.
#[derive(Clone, Copy)]
struct LiveStream {
    channel: LiveChannel,
    clock: Clock,
}

enum Step {
    AwaitingServices,
    SettingClock,
    ReadingFeatures,
    ReadingWatchInfo,
    Binding,
    Syncing(HistorySync),
    Streaming(LiveStream),
    /// Waits until the watch answers the switch off.
    Closing,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl EastApexSession {
    pub fn new(config: SessionConfig) -> Self {
        EastApexSession {
            config,
            purpose: Purpose::History,
            link: Link::new(),
            step: Step::AwaitingServices,
        }
    }

    /// Streams heart rate, stress or SpO2 from the watch's real-time report until stopped.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let stream = LiveStream {
            channel: LiveChannel::try_from(live.measurement)?,
            clock: live.clock,
        };
        Ok(EastApexSession {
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
            (step, _) => unchanged(step),
        }
    }

    /// Subscribes in the vendor's order, asks for the MTU, then sets the clock once the watch counts as connected.
    fn connect(&self, characteristics: &[Characteristic]) -> Advance {
        for characteristic in REQUIRED_CHARACTERISTICS {
            require(characteristics, characteristic)?;
        }
        let subscriptions = SUBSCRIPTION_ORDER
            .into_iter()
            .filter(|characteristic| characteristics.contains(characteristic))
            .map(Request::Subscribe);
        let mtu = [
            Request::RequestMtu { mtu: REQUESTED_MTU },
            Request::Pause {
                milliseconds: SETTLE_AFTER_MTU_REQUEST_MS,
            },
        ];
        let set_time = self.link.command(&set_time_request(
            self.config.now,
            self.config.offset,
            self.config.hour_system,
        ));
        let requests = subscriptions.chain(mtu).chain(set_time).collect();
        Ok((Step::SettingClock, requesting(requests)))
    }

    /// History pieces can hold several frames; each goes to the step in turn.
    fn receive(&mut self, step: Step, characteristic: Characteristic, piece: &[u8]) -> Advance {
        let frames = self.link.receive(characteristic, piece);
        frames.into_iter().try_fold(
            (step, Progress::default()),
            |(step, progress), (channel, frame)| {
                let (step, next) = self.take_frame(step, channel, &frame)?;
                Ok((step, merged(progress, next)))
            },
        )
    }

    fn take_frame(&mut self, step: Step, channel: Channel, frame: &Frame) -> Advance {
        match (channel, step) {
            (Channel::Commands, step) => self.take_reply(step, frame),
            (Channel::Events, step) => self.take_event(step, frame),
            (Channel::History, Step::Syncing(sync)) => self.take_history(sync, frame),
            (Channel::History, step) => unchanged(step),
        }
    }

    /// One command is in flight on 8801, so a reply moves the step on; another command answers something else.
    fn take_reply(&self, step: Step, frame: &Frame) -> Advance {
        match step {
            Step::SettingClock => on_answer(frame, decode_respond, step, |()| {
                self.ask(Step::ReadingFeatures, &features_request())
            }),
            Step::ReadingFeatures => on_answer(frame, check_features_reply, step, |()| {
                self.ask(Step::ReadingWatchInfo, &watch_info_request())
            }),
            Step::ReadingWatchInfo => on_answer(frame, decode_watch_info, step, |info| {
                self.bind_when_unbound(info.binding)
            }),
            Step::Binding => on_answer(frame, decode_respond, step, |()| self.start()),
            Step::Streaming(_) => {
                answer(frame, decode_respond)?;
                unchanged(step)
            }
            Step::Closing => on_answer(frame, decode_respond, step, |()| {
                Ok((Step::Finished, finished()))
            }),
            Step::Syncing(sync) => {
                answer(frame, decode_respond)?;
                unchanged(Step::Syncing(sync))
            }
            step => unchanged(step),
        }
    }

    /// The vendor app binds only a watch that reads unbound.
    fn bind_when_unbound(&self, binding: BindingState) -> Advance {
        match binding {
            BindingState::Unbound => {
                let bind = bind_request(self.config.bluetooth_address);
                self.ask(Step::Binding, &bind)
            }
            BindingState::Bound | BindingState::Other(_) => self.start(),
        }
    }

    fn start(&self) -> Advance {
        match self.purpose {
            Purpose::History => self.start_history(),
            Purpose::Live(stream) => {
                self.ask(Step::Streaming(stream), &LiveChannel::start_request())
            }
        }
    }

    fn start_history(&self) -> Advance {
        let sync = HistorySync::new(self.config.offset);
        let upload = sync.request();
        self.ask(Step::Syncing(sync), &upload)
    }

    /// Every history frame is acked as soon as it is parsed, decoded or not.
    fn take_history(&self, mut sync: HistorySync, frame: &Frame) -> Advance {
        let ack = self.link.ack(&history_ack(frame)?);
        let samples = sync.take(frame)?;
        let progress = Progress {
            requests: ack,
            samples,
            ..Progress::default()
        };
        Ok((Step::Syncing(sync), progress))
    }

    fn take_event(&mut self, step: Step, frame: &Frame) -> Advance {
        if let Step::Streaming(stream) = step
            && let Some(sample) = stream.channel.sample(frame, (stream.clock)())?
        {
            let progress = Progress {
                samples: vec![sample],
                ..Progress::default()
            };
            return Ok((step, progress));
        }
        match (decode_event(frame)?, step) {
            (WatchEvent::MtuReported(piece_size), step) => {
                self.link.resize(piece_size);
                unchanged(step)
            }
            (WatchEvent::HistoryUploadFinished, Step::Syncing(_)) => {
                Ok((Step::Finished, finished()))
            }
            (_, step) => unchanged(step),
        }
    }

    fn ask(&self, step: Step, frame: &[u8]) -> Advance {
        Ok((step, requesting(self.link.command(frame))))
    }
}

impl Session for EastApexSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    /// A live vital closes once the watch answers the switch off; anything else ends at once.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Streaming(_) = std::mem::replace(&mut self.step, Step::Finished) else {
            return Ok(finished());
        };
        self.step = Step::Closing;
        Ok(requesting(self.link.command(&LiveChannel::stop_request())))
    }
}

/// Moves on with the decoded reply, or stays at `waiting` when the frame carries another command.
fn on_answer<T>(
    frame: &Frame,
    decode: fn(&Frame) -> Result<T, Error>,
    waiting: Step,
    next: impl FnOnce(T) -> Advance,
) -> Advance {
    match answer(frame, decode)? {
        Some(reply) => next(reply),
        None => unchanged(waiting),
    }
}

/// The decoded reply, or `None` when the frame carries another command.
fn answer<T>(frame: &Frame, decode: fn(&Frame) -> Result<T, Error>) -> Result<Option<T>, Error> {
    match decode(frame) {
        Ok(reply) => Ok(Some(reply)),
        Err(Error::UnexpectedCommand { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn require(
    characteristics: &[Characteristic],
    characteristic: Characteristic,
) -> Result<(), Error> {
    if characteristics.contains(&characteristic) {
        Ok(())
    } else {
        Err(Error::MissingCharacteristic { characteristic })
    }
}

fn merged(mut first: Progress, second: Progress) -> Progress {
    first.requests.extend(second.requests);
    first.samples.extend(second.samples);
    first.finished |= second.finished;
    first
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
        hour_system: HourSystem::TwentyFourHour,
        bluetooth_address: [0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC],
    };
    const SET_TIME_FIRST_PIECE: [u8; 20] = [
        0xEA, 0x13, 0x00, 0x05, 0x00, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x0A, 0x38,
        0x01, 0x40, 0x01, 0x48, 0x05,
    ];
    const SET_TIME_LAST_PIECE: [u8; 3] = [0x50, 0x1E, 0xEF];
    const BIND: [u8; 24] = [
        0xEA, 0x14, 0x00, 0x06, 0x00, 0x08, 0x02, 0x12, 0x0C, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36,
        0x37, 0x38, 0x39, 0x41, 0x42, 0x43, 0x20, 0x3C, 0xEF,
    ];
    const RESPOND: [u8; 8] = [0xEA, 0x04, 0x00, 0x01, 0x00, 0x08, 0x05, 0xEF];
    const REJECTED: [u8; 10] = [0xEA, 0x06, 0x00, 0x01, 0x00, 0x08, 0x05, 0x10, 0x01, 0xEF];
    const FEATURES_REPLY: [u8; 8] = [0xEA, 0x04, 0x00, 0x2C, 0x00, 0x08, 0x01, 0xEF];
    const UNBOUND_WATCH_INFO: [u8; 8] = [0xEA, 0x04, 0x00, 0x03, 0x00, 0x20, 0x01, 0xEF];
    const BOUND_WATCH_INFO: [u8; 6] = [0xEA, 0x02, 0x00, 0x03, 0x00, 0xEF];
    const MTU_REPORT_128: [u8; 9] = [0xEA, 0x05, 0x00, 0xD6, 0x07, 0x08, 0x80, 0x01, 0xEF];
    const UPLOAD: [u8; 8] = [0xEA, 0x04, 0x00, 0x1D, 0x00, 0x40, 0x08, 0xEF];

    fn reply(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: COMMANDS,
            value: value.to_vec(),
        }
    }

    fn write(value: &[u8]) -> Request {
        Request::Write {
            characteristic: COMMANDS,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn session_after(events: Vec<Event>) -> EastApexSession {
        let mut session = EastApexSession::new(CONFIG);
        let connected = Event::Connected {
            characteristics: vec![COMMANDS, EVENTS, HISTORY, OTA_CONTROL],
        };
        for event in [connected].into_iter().chain(events) {
            let _ = session.handle(event);
        }
        session
    }

    fn session_reading_watch_info() -> EastApexSession {
        session_after(vec![reply(&RESPOND), reply(&FEATURES_REPLY)])
    }

    fn requests_after(session: &mut EastApexSession, event: Event) -> Option<Vec<Request>> {
        session.handle(event).ok().map(|progress| progress.requests)
    }

    fn error_after(session: &mut EastApexSession, event: Event) -> Option<Error> {
        session
            .handle(event)
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_watch_without_the_8803_history_characteristic() {
        let mut session = EastApexSession::new(CONFIG);
        let connected = Event::Connected {
            characteristics: vec![COMMANDS, EVENTS, OTA_CONTROL],
        };

        assert_eq!(
            error_after(&mut session, connected),
            Some(Error::MissingCharacteristic {
                characteristic: HISTORY
            })
        );
    }

    #[test]
    fn subscribes_in_the_vendor_order_asks_the_mtu_then_sets_the_clock() {
        let mut session = EastApexSession::new(CONFIG);
        let connected = Event::Connected {
            characteristics: vec![OTA_CONTROL, HISTORY, EVENTS, COMMANDS],
        };

        assert_eq!(
            requests_after(&mut session, connected),
            Some(vec![
                Request::Subscribe(COMMANDS),
                Request::Subscribe(EVENTS),
                Request::Subscribe(HISTORY),
                Request::Subscribe(OTA_CONTROL),
                Request::RequestMtu { mtu: 128 },
                Request::Pause {
                    milliseconds: 3_000
                },
                write(&SET_TIME_FIRST_PIECE),
                write(&SET_TIME_LAST_PIECE),
            ])
        );
    }

    #[test]
    fn skips_the_ota_subscription_when_the_watch_lacks_9901() {
        let mut session = EastApexSession::new(CONFIG);
        let connected = Event::Connected {
            characteristics: vec![COMMANDS, EVENTS, HISTORY],
        };

        assert_eq!(
            requests_after(&mut session, connected).map(|requests| requests[3].clone()),
            Some(Request::RequestMtu { mtu: 128 })
        );
    }

    #[test]
    fn reads_the_features_once_the_clock_is_set() {
        let mut session = session_after(vec![]);

        assert_eq!(
            requests_after(&mut session, reply(&RESPOND)),
            Some(vec![write(&[
                0xEA, 0x04, 0x00, 0x02, 0x00, 0x08, 0x2C, 0xEF
            ])])
        );
    }

    #[test]
    fn fails_when_the_watch_rejects_the_clock() {
        let mut session = session_after(vec![]);

        assert_eq!(
            error_after(&mut session, reply(&REJECTED)),
            Some(Error::Rejected { code: 1 })
        );
    }

    #[test]
    fn ignores_a_reply_to_another_command_while_setting_the_clock() {
        let mut session = session_after(vec![]);

        assert_eq!(
            session.handle(reply(&FEATURES_REPLY)).ok(),
            Some(Progress::default())
        );
    }

    #[test]
    fn reads_the_watch_info_after_the_features() {
        let mut session = session_after(vec![reply(&RESPOND)]);

        assert_eq!(
            requests_after(&mut session, reply(&FEATURES_REPLY)),
            Some(vec![write(&[
                0xEA, 0x04, 0x00, 0x02, 0x00, 0x08, 0x03, 0xEF
            ])])
        );
    }

    #[test]
    fn binds_an_unbound_watch_with_its_address_in_20_byte_pieces() {
        let mut session = session_reading_watch_info();

        assert_eq!(
            requests_after(&mut session, reply(&UNBOUND_WATCH_INFO)),
            Some(vec![write(&BIND[..20]), write(&BIND[20..])])
        );
    }

    #[test]
    fn writes_the_bind_whole_after_the_watch_reports_its_mtu() {
        let mut session = session_reading_watch_info();
        let _ = session.handle(Event::Notified {
            characteristic: EVENTS,
            value: MTU_REPORT_128.to_vec(),
        });

        assert_eq!(
            requests_after(&mut session, reply(&UNBOUND_WATCH_INFO)),
            Some(vec![write(&BIND)])
        );
    }

    #[test]
    fn asks_for_the_upload_without_binding_a_bound_watch() {
        let mut session = session_reading_watch_info();

        assert_eq!(
            requests_after(&mut session, reply(&BOUND_WATCH_INFO)),
            Some(vec![write(&UPLOAD)])
        );
    }

    #[test]
    fn fails_when_the_watch_rejects_the_bind() {
        let mut session = session_after(vec![
            reply(&RESPOND),
            reply(&FEATURES_REPLY),
            reply(&UNBOUND_WATCH_INFO),
        ]);

        assert_eq!(
            error_after(&mut session, reply(&REJECTED)),
            Some(Error::Rejected { code: 1 })
        );
    }

    #[test]
    fn fails_when_the_watch_rejects_the_upload() {
        let mut session = session_reading_watch_info();
        let _ = session.handle(reply(&BOUND_WATCH_INFO));

        assert_eq!(
            error_after(&mut session, reply(&REJECTED)),
            Some(Error::Rejected { code: 1 })
        );
    }

    const CAMERA_EVENT: [u8; 8] = [0xEA, 0x04, 0x00, 0xD1, 0x07, 0x08, 0x02, 0xEF];
    const UPLOAD_FINISHED: [u8; 8] = [0xEA, 0x04, 0x00, 0xD1, 0x07, 0x08, 0x08, 0xEF];
    const SLEEP_BEGIN: [u8; 36] = [
        0xEA, 0x20, 0x00, 0xBA, 0x0B, 0x12, 0x08, 0x08, 0x98, 0x9F, 0xAC, 0xD8, 0x06, 0x10, 0x01,
        0x12, 0x08, 0x08, 0xF0, 0xA3, 0xAC, 0xD8, 0x06, 0x10, 0x04, 0x12, 0x08, 0x08, 0xB0, 0xC9,
        0xAC, 0xD8, 0x06, 0x10, 0x05, 0xEF,
    ];
    const SLEEP_END: [u8; 38] = [
        0xEA, 0x22, 0x00, 0xBA, 0x0B, 0x08, 0x02, 0x12, 0x08, 0x08, 0xC8, 0xF3, 0xAC, 0xD8, 0x06,
        0x10, 0x03, 0x12, 0x08, 0x08, 0x88, 0xE4, 0xAD, 0xD8, 0x06, 0x10, 0x02, 0x12, 0x08, 0x08,
        0x8C, 0xEB, 0xAD, 0xD8, 0x06, 0x10, 0x06, 0xEF,
    ];
    const ACTIVITY: [u8; 38] = [
        0xEA, 0x22, 0x00, 0xB9, 0x0B, 0x08, 0x03, 0x12, 0x12, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06,
        0x10, 0x78, 0x18, 0x94, 0x23, 0x20, 0xA8, 0x46, 0x28, 0x3C, 0x30, 0x5C, 0x12, 0x08, 0x08,
        0xE4, 0x9C, 0xAE, 0xD8, 0x06, 0x10, 0x50, 0xEF,
    ];
    const HEART_RATE: [u8; 29] = [
        0xEA, 0x19, 0x00, 0xBB, 0x0B, 0x08, 0x03, 0x12, 0x08, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06,
        0x10, 0x48, 0x12, 0x09, 0x08, 0xD4, 0x9E, 0xAE, 0xD8, 0x06, 0x10, 0xAC, 0x02, 0xEF,
    ];
    const SPO2: [u8; 18] = [
        0xEA, 0x0E, 0x00, 0xBE, 0x0B, 0x08, 0x03, 0x12, 0x08, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06,
        0x10, 0x61, 0xEF,
    ];
    const STRESS: [u8; 20] = [
        0xEA, 0x10, 0x00, 0xBF, 0x0B, 0x08, 0x03, 0x12, 0x0A, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06,
        0x10, 0x2A, 0x18, 0x02, 0xEF,
    ];
    const RESTING_HEART_RATE: [u8; 18] = [
        0xEA, 0x0E, 0x00, 0xC2, 0x0B, 0x08, 0x03, 0x12, 0x08, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06,
        0x10, 0x3A, 0xEF,
    ];
    const ACK_RESTING_HEART_RATE: [u8; 11] = [
        0xEA, 0x07, 0x00, 0xB8, 0x0B, 0x08, 0xC2, 0x17, 0x10, 0x03, 0xEF,
    ];
    const ACK_HEART_RATE: [u8; 11] = [
        0xEA, 0x07, 0x00, 0xB8, 0x0B, 0x08, 0xBB, 0x17, 0x10, 0x03, 0xEF,
    ];
    const ACK_SPO2: [u8; 11] = [
        0xEA, 0x07, 0x00, 0xB8, 0x0B, 0x08, 0xBE, 0x17, 0x10, 0x03, 0xEF,
    ];

    fn notified(characteristic: Characteristic, value: &[u8]) -> Event {
        Event::Notified {
            characteristic,
            value: value.to_vec(),
        }
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![COMMANDS, EVENTS, HISTORY, OTA_CONTROL],
                },
            ),
            ("subscribed", Event::Subscribed(COMMANDS)),
            ("mtu changed", Event::MtuChanged { mtu: 128 }),
            ("written", Event::Written(COMMANDS)),
            ("mtu report", notified(EVENTS, &MTU_REPORT_128)),
            ("clock set", reply(&RESPOND)),
            ("camera", notified(EVENTS, &CAMERA_EVENT)),
            ("features", reply(&FEATURES_REPLY)),
            ("watch info", reply(&UNBOUND_WATCH_INFO)),
            ("bound", reply(&RESPOND)),
            ("upload accepted", reply(&RESPOND)),
            ("sleep begin", notified(HISTORY, &SLEEP_BEGIN)),
            ("sleep end first piece", notified(HISTORY, &SLEEP_END[..20])),
            ("sleep end last piece", notified(HISTORY, &SLEEP_END[20..])),
            ("activity", notified(HISTORY, &ACTIVITY)),
            (
                "heart rate and spo2",
                notified(HISTORY, &[&HEART_RATE[..], &SPO2[..]].concat()),
            ),
            ("stress", notified(HISTORY, &STRESS)),
            ("resting heart rate", notified(HISTORY, &RESTING_HEART_RATE)),
            ("upload finished", notified(EVENTS, &UPLOAD_FINISHED)),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = EastApexSession::new(CONFIG);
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

    fn ack(value: &[u8]) -> Request {
        Request::Write {
            characteristic: HISTORY,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    #[test]
    fn conversation_asks_for_the_upload_once_bound() {
        assert_eq!(
            progress_after("bound").map(|progress| progress.requests),
            Some(vec![write(&UPLOAD)])
        );
    }

    #[test]
    fn conversation_acks_each_frame_glued_into_one_notification() {
        assert_eq!(
            progress_after("heart rate and spo2").map(|progress| progress.requests),
            Some(vec![ack(&ACK_HEART_RATE), ack(&ACK_SPO2)])
        );
    }

    #[test]
    fn conversation_acks_the_resting_heart_rate_frame() {
        assert_eq!(
            progress_after("resting heart rate").map(|progress| progress.requests),
            Some(vec![ack(&ACK_RESTING_HEART_RATE)])
        );
    }

    #[test]
    fn conversation_ignores_events_no_step_waits_for() {
        let ignored = [
            "subscribed",
            "mtu changed",
            "written",
            "mtu report",
            "camera",
            "upload accepted",
            "sleep end first piece",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_finishes_once_the_watch_reports_the_upload_over() {
        assert_eq!(
            progress_after("upload finished")
                .map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn conversation_turns_the_upload_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let at_8_00 = 1_795_919_400;
        let at_8_01 = 1_795_919_460;

        assert_eq!(
            samples,
            Ok(vec![
                sample(
                    1_795_887_600,
                    1_795_892_400,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    1_795_892_400,
                    1_795_897_800,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(
                    1_795_897_800,
                    1_795_912_200,
                    Measurement::Sleep(SleepStage::Rem)
                ),
                sample(
                    1_795_912_200,
                    1_795_913_100,
                    Measurement::Sleep(SleepStage::Awake)
                ),
                sample(at_8_00, at_8_00, Measurement::StepCount(120)),
                sample(at_8_00, at_8_00, Measurement::Distance { meters: 90 }),
                sample(
                    at_8_00,
                    at_8_00,
                    Measurement::ActiveEnergy { joules: 18828 }
                ),
                sample(at_8_01, at_8_01, Measurement::StepCount(80)),
                sample(at_8_01, at_8_01, Measurement::Distance { meters: 0 }),
                sample(at_8_01, at_8_01, Measurement::ActiveEnergy { joules: 0 }),
                sample(at_8_00, at_8_00, Measurement::HeartRate { bpm: 72 }),
                sample(
                    at_8_00,
                    at_8_00,
                    Measurement::OxygenSaturation { percent: 97 }
                ),
                sample(at_8_00, at_8_00, Measurement::Stress { score: 42 }),
                sample(
                    1_795_890_600,
                    1_795_977_000,
                    Measurement::RestingHeartRate { bpm: 58 }
                ),
            ])
        );
    }

    const REAL_TIME_START: [u8; 8] = [0xEA, 0x04, 0x00, 0x34, 0x00, 0x08, 0x01, 0xEF];
    const REAL_TIME_STOP: [u8; 6] = [0xEA, 0x02, 0x00, 0x34, 0x00, 0xEF];
    const REAL_TIME_REPORT: [u8; 12] = [
        0xEA, 0x08, 0x00, 0xD7, 0x07, 0x28, 0x48, 0x30, 0x2A, 0x38, 0x61, 0xEF,
    ];
    const REAL_TIME_REPORT_WITHOUT_HEART_RATE: [u8; 10] =
        [0xEA, 0x06, 0x00, 0xD7, 0x07, 0x30, 0x2A, 0x38, 0x61, 0xEF];
    const MEASUREMENT_REPORT: [u8; 10] =
        [0xEA, 0x06, 0x00, 0xD9, 0x07, 0x08, 0x01, 0x10, 0x48, 0xEF];

    fn session_clock() -> UnixSeconds {
        UnixSeconds(1_796_000_000)
    }

    fn live_session(measurement: LiveMeasurement) -> Result<EastApexSession, SessionError> {
        let live = LiveSettings {
            measurement,
            clock: session_clock,
        };
        Ok(EastApexSession::live(CONFIG, live)?)
    }

    /// A live session that has asked the bound watch to switch the real-time report on.
    fn streaming(measurement: LiveMeasurement) -> EastApexSession {
        let mut session = live_session(measurement).expect("the measurement is streamed");
        let connected = Event::Connected {
            characteristics: vec![COMMANDS, EVENTS, HISTORY, OTA_CONTROL],
        };
        for event in [
            connected,
            reply(&RESPOND),
            reply(&FEATURES_REPLY),
            reply(&BOUND_WATCH_INFO),
        ] {
            session.handle(event).expect("the handshake goes through");
        }
        session
    }

    fn report(value: &[u8]) -> Event {
        notified(EVENTS, value)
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

    #[test]
    fn switches_the_real_time_report_on_once_the_watch_is_bound() {
        let mut session = live_session(LiveMeasurement::HeartRate).expect("heart rate streams");
        for event in [
            Event::Connected {
                characteristics: vec![COMMANDS, EVENTS, HISTORY],
            },
            reply(&RESPOND),
            reply(&FEATURES_REPLY),
        ] {
            session.handle(event).expect("the handshake goes through");
        }

        assert_eq!(
            requests_after(&mut session, reply(&BOUND_WATCH_INFO)),
            Some(vec![write(&REAL_TIME_START)])
        );
    }

    #[test]
    fn dates_a_live_heart_rate_by_the_clock() {
        assert_eq!(
            live_samples(LiveMeasurement::HeartRate, report(&REAL_TIME_REPORT)),
            Some(vec![instant(Measurement::HeartRate { bpm: 72 })])
        );
    }

    #[test]
    fn takes_the_stress_score_from_the_real_time_report() {
        assert_eq!(
            live_samples(LiveMeasurement::Stress, report(&REAL_TIME_REPORT)),
            Some(vec![instant(Measurement::Stress { score: 42 })])
        );
    }

    #[test]
    fn takes_the_oxygen_saturation_from_the_real_time_report() {
        assert_eq!(
            live_samples(LiveMeasurement::OxygenSaturation, report(&REAL_TIME_REPORT)),
            Some(vec![instant(Measurement::OxygenSaturation { percent: 97 })])
        );
    }

    #[test]
    fn gives_no_heart_rate_for_a_report_without_one() {
        assert_eq!(
            live_samples(
                LiveMeasurement::HeartRate,
                report(&REAL_TIME_REPORT_WITHOUT_HEART_RATE)
            ),
            Some(Vec::new())
        );
    }

    #[test]
    fn keeps_a_low_oxygen_saturation() {
        let low_oxygen = [0xEA, 0x04, 0x00, 0xD7, 0x07, 0x38, 0x58, 0xEF];

        assert_eq!(
            live_samples(LiveMeasurement::OxygenSaturation, report(&low_oxygen)),
            Some(vec![instant(Measurement::OxygenSaturation { percent: 88 })])
        );
    }

    #[test]
    fn keeps_a_stress_above_100() {
        let high_stress = [0xEA, 0x04, 0x00, 0xD7, 0x07, 0x30, 0x65, 0xEF];

        assert_eq!(
            live_samples(LiveMeasurement::Stress, report(&high_stress)),
            Some(vec![instant(Measurement::Stress { score: 101 })])
        );
    }

    #[test]
    fn gives_no_reading_for_a_measurement_report() {
        assert_eq!(
            live_samples(LiveMeasurement::HeartRate, report(&MEASUREMENT_REPORT)),
            Some(Vec::new())
        );
    }

    #[test]
    fn fails_when_the_watch_rejects_the_real_time_switch() {
        let mut session = streaming(LiveMeasurement::HeartRate);

        assert_eq!(
            error_after(&mut session, reply(&REJECTED)),
            Some(Error::Rejected { code: 1 })
        );
    }

    #[test]
    fn sends_the_switch_off_once_stopped_while_streaming() {
        let stopped = streaming(LiveMeasurement::HeartRate).stop();

        assert_eq!(
            stopped.map(|progress| progress.requests).ok(),
            Some(vec![write(&REAL_TIME_STOP)])
        );
    }

    #[test]
    fn stays_open_until_the_watch_answers_the_switch_off() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        let stopped = session.stop().expect("the switch off goes out");

        assert!(!stopped.finished);
    }

    #[test]
    fn stays_open_for_a_reading_that_arrives_after_the_switch_off() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        session.stop().expect("the switch off goes out");

        assert_eq!(
            session
                .handle(report(&REAL_TIME_REPORT))
                .map(|progress| progress.finished)
                .ok(),
            Some(false)
        );
    }

    #[test]
    fn finishes_once_the_watch_answers_the_switch_off() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        session.stop().expect("the switch off goes out");

        assert_eq!(
            session
                .handle(reply(&RESPOND))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_before_streaming() {
        let mut session = live_session(LiveMeasurement::HeartRate).expect("heart rate streams");

        assert_eq!(
            session.stop().map(|progress| progress.finished).ok(),
            Some(true)
        );
    }

    #[test]
    fn refuses_a_live_measurement_eastapex_cannot_stream() {
        let live = LiveSettings {
            measurement: LiveMeasurement::Activity,
            clock: session_clock,
        };

        assert_eq!(
            EastApexSession::live(CONFIG, live).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Activity))
        );
    }
}
