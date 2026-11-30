use super::Error;
use super::commands::{
    BoundWatch, DeviceId, decode_bound_watch, decode_status, identity_create_request,
    is_acknowledged_push, is_device_info, session_create_request, set_time_request,
    set_time_zone_request,
};
use super::frame::{Frame, FrameAssembler};
use super::link::Link;
use super::records::ActivityRecord;
use super::state::SyncState;
use super::sync::HistorySync;
use crate::session::{
    Characteristic, Event, Progress, Request, SavedState, Session, SessionError, Uuid,
};
use crate::time::{LocalDateTime, UtcOffset};

const SERVICE: Uuid = Uuid(0x6E40_0001_B5A3_F393_E0A9_E50E_24DC_CA9E);
const COMMANDS: Characteristic = Characteristic {
    service: SERVICE,
    uuid: Uuid(0x6E40_0002_B5A3_F393_E0A9_E50E_24DC_CA9E),
};
const REPLIES: Characteristic = Characteristic {
    service: SERVICE,
    uuid: Uuid(0x6E40_0003_B5A3_F393_E0A9_E50E_24DC_CA9E),
};
const SETTLE_AFTER_SUBSCRIBING_MS: u32 = 1_000;
const REQUESTED_MTU: u16 = 512;

/// The first connect binds; every later one logs in with what the bind returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pairing {
    /// An id the app picks at random below 2^31 - 1.
    Bind(DeviceId),
    LogIn(BoundWatch),
}

impl Pairing {
    fn bound_watch(&self) -> Option<BoundWatch> {
        match self {
            Pairing::Bind(_) => None,
            Pairing::LogIn(watch) => Some(watch.clone()),
        }
    }
}

/// What the phone knows before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now: the watch's time zone and the base of its record times.
    pub offset: UtcOffset,
    pub pairing: Pairing,
    /// The last activity record an earlier session read, so the day's steps continue from its total.
    pub last_activity: Option<ActivityRecord>,
}

/// One SMA history sync: subscribe, raise the MTU, bind or log in, set the clock, then read and delete each history.
pub struct SmaSession {
    config: SessionConfig,
    replies: FrameAssembler,
    step: Step,
    bound_watch: Option<BoundWatch>,
    last_activity: Option<ActivityRecord>,
}

enum Step {
    AwaitingServices,
    ExchangingMtu,
    Binding(Link),
    LoggingIn(Link, HistorySync),
    SettingTimeZone(Link, HistorySync),
    SettingTime(Link, HistorySync),
    Syncing(Link, HistorySync),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl SmaSession {
    pub fn new(config: SessionConfig) -> Self {
        SmaSession {
            replies: FrameAssembler::default(),
            step: Step::AwaitingServices,
            bound_watch: config.pairing.bound_watch(),
            last_activity: config.last_activity,
            config,
        }
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                connect(&characteristics)
            }
            (Step::ExchangingMtu, Event::MtuChanged { mtu }) => {
                self.bind_or_log_in(Link::new(COMMANDS, mtu))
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

    fn bind_or_log_in(&self, mut link: Link) -> Advance {
        match &self.config.pairing {
            Pairing::Bind(device_id) => {
                let requests = link.request(identity_create_request(*device_id)?);
                Ok((Step::Binding(link), requesting(requests)))
            }
            Pairing::LogIn(watch) => {
                let requests = link.request(session_create_request(watch.device_id)?);
                let step = Step::LoggingIn(link, self.history_of(watch));
                Ok((step, requesting(requests)))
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
        let acknowledgement = step
            .link()
            .filter(|_| is_acknowledged_push(frame))
            .map(|link| link.acknowledge(frame))
            .unwrap_or_default();
        let (step, progress) = self.take_reply(step, frame)?;
        let requests = acknowledgement
            .into_iter()
            .chain(progress.requests)
            .collect();
        Ok((
            step,
            Progress {
                requests,
                ..progress
            },
        ))
    }

    /// The vendor drops the content of a NACK reply, so a step that reads the reply keeps waiting.
    fn take_reply(&mut self, step: Step, frame: &Frame) -> Advance {
        match step {
            Step::Binding(link) if is_device_info(frame) => self.bound(link, frame),
            Step::Binding(link) if link.is_answered_by(frame) && !frame.is_nack => {
                decode_status(&frame.payload)?;
                unchanged(Step::Binding(link))
            }
            Step::LoggingIn(link, history) if link.is_answered_by(frame) && !frame.is_nack => {
                decode_status(&frame.payload)?;
                self.set_time_zone(link, history)
            }
            Step::SettingTimeZone(link, history) if link.is_answered_by(frame) => {
                self.set_time(link, history)
            }
            Step::SettingTime(link, history) if link.is_answered_by(frame) => {
                request_history(link, history)
            }
            Step::Syncing(link, history) if link.is_answered_by(frame) => {
                self.take_history_reply(link, history, frame)
            }
            step => unchanged(step),
        }
    }

    fn bound(&mut self, link: Link, device_info: &Frame) -> Advance {
        let watch = decode_bound_watch(&device_info.payload)?;
        let history = self.history_of(&watch);
        self.bound_watch = Some(watch);
        self.set_time_zone(link, history)
    }

    fn history_of(&self, watch: &BoundWatch) -> HistorySync {
        HistorySync::new(watch, self.config.offset, self.config.last_activity)
    }

    fn set_time_zone(&self, mut link: Link, history: HistorySync) -> Advance {
        let requests = link.request(set_time_zone_request(self.config.offset)?);
        Ok((Step::SettingTimeZone(link, history), requesting(requests)))
    }

    fn set_time(&self, mut link: Link, history: HistorySync) -> Advance {
        let requests = link.request(set_time_request(self.config.now)?);
        Ok((Step::SettingTime(link, history), requesting(requests)))
    }

    fn take_history_reply(
        &mut self,
        link: Link,
        mut history: HistorySync,
        reply: &Frame,
    ) -> Advance {
        let Some(samples) = history.take(reply)? else {
            return unchanged(Step::Syncing(link, history));
        };
        self.last_activity = history.last_activity();
        let (step, progress) = request_history(link, history)?;
        Ok((
            step,
            Progress {
                samples,
                ..progress
            },
        ))
    }
}

impl Session for SmaSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    fn saved_state(&self) -> Option<SavedState> {
        let watch = self.bound_watch.clone()?;
        let state = SyncState {
            watch,
            last_activity: self.last_activity,
        };
        Some(state.to_saved_state())
    }
}

impl Step {
    fn link(&self) -> Option<&Link> {
        match self {
            Step::Binding(link)
            | Step::LoggingIn(link, _)
            | Step::SettingTimeZone(link, _)
            | Step::SettingTime(link, _)
            | Step::Syncing(link, _) => Some(link),
            Step::AwaitingServices | Step::ExchangingMtu | Step::Finished => None,
        }
    }
}

/// Notifications first; the vendor continues a second after the descriptor write with the MTU exchange.
fn connect(characteristics: &[Characteristic]) -> Advance {
    for characteristic in [COMMANDS, REPLIES] {
        require(characteristics, characteristic)?;
    }
    let requests = vec![
        Request::Subscribe(REPLIES),
        Request::Pause {
            milliseconds: SETTLE_AFTER_SUBSCRIBING_MS,
        },
        Request::RequestMtu { mtu: REQUESTED_MTU },
    ];
    Ok((Step::ExchangingMtu, requesting(requests)))
}

/// The next read or delete, or the end of the session once every history is read.
fn request_history(mut link: Link, history: HistorySync) -> Advance {
    match history.request() {
        Some(request) => {
            let requests = link.request(request);
            Ok((Step::Syncing(link, history), requesting(requests)))
        }
        None => Ok((Step::Finished, finished())),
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
    use crate::sma::SleepAlgorithm;
    use crate::time::UnixSeconds;

    const NOVEMBER_28_2026_7_PM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 28,
        hour: 19,
        minute: 0,
        second: 0,
    };
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NEW_WATCH: SessionConfig = SessionConfig {
        now: NOVEMBER_28_2026_7_PM,
        offset: INDIA,
        pairing: Pairing::Bind(DeviceId(1)),
        last_activity: None,
    };
    const BIND_ID_1: [u8; 13] = [
        0xAB, 0x01, 0x00, 0x07, 0xD6, 0x72, 0x03, 0x01, 0x20, 0x00, 0x00, 0x00, 0x01,
    ];
    const LOGIN_ID_1: [u8; 13] = [
        0xAB, 0x01, 0x00, 0x07, 0xE5, 0x72, 0x03, 0x02, 0x20, 0x00, 0x00, 0x00, 0x01,
    ];
    const BIND_ACCEPTED: [u8; 10] = [0xAB, 0x11, 0x00, 0x04, 0x44, 0x48, 0x03, 0x01, 0x20, 0x00];
    const BIND_REFUSED: [u8; 10] = [0xAB, 0x11, 0x00, 0x04, 0x85, 0xC9, 0x03, 0x01, 0x20, 0x02];
    /// Id 1, eight data keys and sleep algorithm 0.
    const DEVICE_INFO: [u8; 56] = [
        0xAB, 0x01, 0x00, 0x32, 0x0A, 0x04, 0x03, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x05,
        0x02, 0x05, 0x03, 0x05, 0x04, 0x05, 0x05, 0x05, 0x08, 0x05, 0x09, 0x05, 0x0D, 0x05, 0x0A,
        0x00, 0x52, 0x39, 0x00, 0x41, 0x42, 0x00, 0x4A, 0x4C, 0x00, 0x52, 0x39, 0x00, 0x46, 0x00,
        0x01, 0x02, 0x00, 0x03, 0x43, 0x44, 0x00, 0x00, 0x01, 0x00, 0x00,
    ];
    const DEVICE_INFO_ACK: [u8; 9] = [0xAB, 0x11, 0x00, 0x03, 0x90, 0xF1, 0x03, 0x01, 0x00];
    const LOGIN_ACCEPTED: [u8; 10] = [0xAB, 0x11, 0x00, 0x04, 0x44, 0xB8, 0x03, 0x02, 0x20, 0x00];
    const LOGIN_NACK: [u8; 10] = [0xAB, 0x31, 0x00, 0x04, 0x44, 0xB8, 0x03, 0x02, 0x20, 0x00];
    const LOGIN_REFUSED: [u8; 10] = [0xAB, 0x11, 0x00, 0x04, 0x84, 0x79, 0x03, 0x02, 0x20, 0x01];
    const TIME_ZONE_INDIA: [u8; 10] = [0xAB, 0x01, 0x00, 0x04, 0xB6, 0x21, 0x02, 0x02, 0x00, 0x16];
    const TIME_ZONE_SET: [u8; 9] = [0xAB, 0x11, 0x00, 0x03, 0xA0, 0xA0, 0x02, 0x02, 0x00];
    const TIME_7_PM: [u8; 15] = [
        0xAB, 0x01, 0x00, 0x09, 0x02, 0x89, 0x02, 0x01, 0x00, 0x1A, 0x0B, 0x1C, 0x13, 0x00, 0x00,
    ];
    const TIME_SET: [u8; 9] = [0xAB, 0x11, 0x00, 0x03, 0x50, 0xA0, 0x02, 0x01, 0x00];
    const BATTERY_PUSH: [u8; 10] = [0xAB, 0x01, 0x00, 0x04, 0x87, 0x31, 0x02, 0x03, 0x00, 0x55];
    const BATTERY_ACK: [u8; 9] = [0xAB, 0x11, 0x00, 0x03, 0x30, 0xA1, 0x02, 0x03, 0x00];
    const ACTIVITY_READ: [u8; 9] = [0xAB, 0x01, 0x00, 0x03, 0xAD, 0x10, 0x05, 0x02, 0x10];
    const TEMPERATURE_READ: [u8; 9] = [0xAB, 0x01, 0x00, 0x03, 0x0D, 0x16, 0x05, 0x08, 0x10];
    const STRESS_READ: [u8; 9] = [0xAB, 0x01, 0x00, 0x03, 0x5D, 0x15, 0x05, 0x0D, 0x10];
    const HEART_RATE_VARIABILITY_READ: [u8; 9] =
        [0xAB, 0x01, 0x00, 0x03, 0x6D, 0x17, 0x05, 0x0A, 0x10];
    const SLEEP_READ: [u8; 9] = [0xAB, 0x01, 0x00, 0x03, 0x9D, 0x12, 0x05, 0x05, 0x10];
    const MIDNIGHT: u32 = 1_795_890_600;
    const SEVEN_AM: u32 = 1_795_915_800;
    const EIGHT_AM: u32 = 1_795_919_400;
    const NINE_AM: u32 = 1_795_923_000;

    fn bound_watch() -> BoundWatch {
        BoundWatch {
            device_id: DeviceId(1),
            data_keys: vec![0x0502, 0x0503],
            sleep_algorithm: SleepAlgorithm(0),
        }
    }

    fn returning_watch() -> SessionConfig {
        SessionConfig {
            pairing: Pairing::LogIn(bound_watch()),
            ..NEW_WATCH
        }
    }

    fn notified(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: REPLIES,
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

    fn session_after_mtu(config: SessionConfig) -> SmaSession {
        let mut session = SmaSession::new(config);
        let _ = session.handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES],
        });
        let _ = session.handle(Event::MtuChanged { mtu: 247 });
        session
    }

    fn requests_after(session: &mut SmaSession, value: &[u8]) -> Option<Vec<Request>> {
        session
            .handle(notified(value))
            .ok()
            .map(|progress| progress.requests)
    }

    fn sma_error(result: Result<Progress, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_watch_without_the_write_characteristic() {
        let mut session = SmaSession::new(NEW_WATCH);
        let result = session.handle(Event::Connected {
            characteristics: vec![REPLIES],
        });

        assert_eq!(
            sma_error(result),
            Some(Error::MissingCharacteristic {
                uuid: COMMANDS.uuid
            })
        );
    }

    #[test]
    fn subscribes_then_waits_a_second_and_asks_for_a_512_byte_mtu() {
        let mut session = SmaSession::new(NEW_WATCH);
        let progress = session.handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES],
        });

        assert_eq!(
            progress.ok().map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(REPLIES),
                Request::Pause {
                    milliseconds: 1_000
                },
                Request::RequestMtu { mtu: 512 },
            ])
        );
    }

    #[test]
    fn binds_a_new_watch_once_the_mtu_is_known() {
        let mut session = SmaSession::new(NEW_WATCH);
        let _ = session.handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES],
        });

        assert_eq!(
            session
                .handle(Event::MtuChanged { mtu: 247 })
                .ok()
                .map(|progress| progress.requests),
            Some(vec![write(&BIND_ID_1)])
        );
    }

    #[test]
    fn logs_in_to_a_bound_watch_once_the_mtu_is_known() {
        let mut session = SmaSession::new(returning_watch());
        let _ = session.handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES],
        });

        assert_eq!(
            session
                .handle(Event::MtuChanged { mtu: 247 })
                .ok()
                .map(|progress| progress.requests),
            Some(vec![write(&LOGIN_ID_1)])
        );
    }

    #[test]
    fn waits_for_the_device_info_after_the_bind_is_accepted() {
        let mut session = session_after_mtu(NEW_WATCH);

        assert_eq!(
            requests_after(&mut session, &BIND_ACCEPTED),
            Some(Vec::new())
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_bind() {
        let mut session = session_after_mtu(NEW_WATCH);

        assert_eq!(
            sma_error(session.handle(notified(&BIND_REFUSED))),
            Some(Error::Rejected { status: 2 })
        );
    }

    #[test]
    fn keeps_what_the_bind_returned() {
        let mut session = session_after_mtu(NEW_WATCH);
        let _ = session.handle(notified(&DEVICE_INFO));

        assert_eq!(
            session
                .saved_state()
                .and_then(|state| SyncState::from_saved_state(&state).ok())
                .map(|state| state.watch.data_keys.len()),
            Some(8)
        );
    }

    #[test]
    fn sets_the_time_zone_once_logged_in() {
        let mut session = session_after_mtu(returning_watch());

        assert_eq!(
            requests_after(&mut session, &LOGIN_ACCEPTED),
            Some(vec![write(&TIME_ZONE_INDIA)])
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_login() {
        let mut session = session_after_mtu(returning_watch());

        assert_eq!(
            sma_error(session.handle(notified(&LOGIN_REFUSED))),
            Some(Error::Rejected { status: 1 })
        );
    }

    #[test]
    fn drops_a_nack_login_reply_as_the_vendor_does() {
        let mut session = session_after_mtu(returning_watch());

        assert_eq!(requests_after(&mut session, &LOGIN_NACK), Some(Vec::new()));
    }

    #[test]
    fn sets_the_time_after_the_time_zone() {
        let mut session = session_after_mtu(returning_watch());
        let _ = session.handle(notified(&LOGIN_ACCEPTED));

        assert_eq!(
            requests_after(&mut session, &TIME_ZONE_SET),
            Some(vec![write(&TIME_7_PM)])
        );
    }

    #[test]
    fn acknowledges_a_battery_push_without_leaving_its_step() {
        let mut session = session_after_mtu(returning_watch());
        let _ = session.handle(notified(&LOGIN_ACCEPTED));
        let _ = session.handle(notified(&BATTERY_PUSH));

        assert_eq!(
            requests_after(&mut session, &TIME_ZONE_SET),
            Some(vec![write(&TIME_7_PM)])
        );
    }

    #[test]
    fn acknowledges_a_battery_push_with_the_documented_frame() {
        let mut session = session_after_mtu(returning_watch());

        assert_eq!(
            requests_after(&mut session, &BATTERY_PUSH),
            Some(vec![write(&BATTERY_ACK)])
        );
    }

    #[test]
    fn ignores_a_stray_chunk() {
        let mut session = session_after_mtu(returning_watch());

        assert_eq!(
            requests_after(&mut session, &[0x01, 0x02]),
            Some(Vec::new())
        );
    }

    #[test]
    fn reads_the_first_listed_history_once_the_time_is_set() {
        let mut session = session_after_mtu(returning_watch());
        let _ = session.handle(notified(&LOGIN_ACCEPTED));
        let _ = session.handle(notified(&TIME_ZONE_SET));

        assert_eq!(
            requests_after(&mut session, &TIME_SET),
            Some(vec![write(&ACTIVITY_READ)])
        );
    }

    #[test]
    fn finishes_once_the_time_is_set_when_the_watch_lists_only_workouts() {
        let workouts_only = BoundWatch {
            data_keys: vec![0x0506],
            ..bound_watch()
        };
        let mut session = session_after_mtu(SessionConfig {
            pairing: Pairing::LogIn(workouts_only),
            ..NEW_WATCH
        });
        let _ = session.handle(notified(&LOGIN_ACCEPTED));
        let _ = session.handle(notified(&TIME_ZONE_SET));

        assert_eq!(
            session
                .handle(notified(&TIME_SET))
                .ok()
                .map(|progress| progress.finished),
            Some(true)
        );
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![COMMANDS, REPLIES],
                },
            ),
            ("subscribed", Event::Subscribed(REPLIES)),
            ("mtu", Event::MtuChanged { mtu: 247 }),
            ("written", Event::Written(COMMANDS)),
            ("bind accepted", notified(&BIND_ACCEPTED)),
            ("device info start", notified(&DEVICE_INFO[..20])),
            ("device info end", notified(&DEVICE_INFO[20..])),
            ("battery push", notified(&BATTERY_PUSH)),
            ("time zone set", notified(&TIME_ZONE_SET)),
            ("time set", notified(&TIME_SET)),
            (
                "activity batch of two",
                notified(&[
                    0xAB, 0x11, 0x00, 0x23, 0x78, 0x34, 0x05, 0x02, 0x10, 0x32, 0x9E, 0x89, 0xF0,
                    0x08, 0x00, 0x03, 0xE8, 0x00, 0x03, 0xD0, 0x90, 0x00, 0x7A, 0x12, 0x00, 0x32,
                    0x9E, 0x98, 0x00, 0x08, 0x00, 0x04, 0xB0, 0x00, 0x04, 0xA7, 0x68, 0x00, 0x90,
                    0xF5, 0x60,
                ]),
            ),
            (
                "activity deleted",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x75, 0x11, 0x05, 0x02, 0x30]),
            ),
            (
                "activity batch of one",
                notified(&[
                    0xAB, 0x11, 0x00, 0x13, 0x3C, 0x3D, 0x05, 0x02, 0x10, 0x32, 0x9E, 0xA6, 0x10,
                    0x08, 0x00, 0x05, 0xDC, 0x00, 0x05, 0xAD, 0x20, 0x00, 0xB7, 0x1B, 0x00,
                ]),
            ),
            (
                "last activity deleted",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x75, 0x11, 0x05, 0x02, 0x30]),
            ),
            (
                "sleep batch of three",
                notified(&[
                    0xAB, 0x11, 0x00, 0x18, 0xEB, 0x16, 0x05, 0x05, 0x10, 0x32, 0x9E, 0x19, 0x70,
                    0x11, 0x00, 0x00, 0x32, 0x9E, 0x43, 0xA0, 0x02, 0x00, 0x00, 0x32, 0x9E, 0x6D,
                    0xD0, 0x03, 0x00, 0x00,
                ]),
            ),
            (
                "sleep deleted",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x45, 0x13, 0x05, 0x05, 0x30]),
            ),
            (
                "no more sleep",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x9D, 0x12, 0x05, 0x05, 0x10]),
            ),
            (
                "heart rate nack",
                notified(&[0xAB, 0x31, 0x00, 0x03, 0x3D, 0x11, 0x05, 0x03, 0x10]),
            ),
            (
                "heart rate batch",
                notified(&[
                    0xAB, 0x11, 0x00, 0x09, 0x2A, 0xDA, 0x05, 0x03, 0x10, 0x32, 0x9E, 0x98, 0x00,
                    0x48, 0x00,
                ]),
            ),
            (
                "heart rate deleted",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0xE5, 0x10, 0x05, 0x03, 0x30]),
            ),
            (
                "no blood pressure",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x0D, 0x13, 0x05, 0x04, 0x10]),
            ),
            (
                "temperature batch",
                notified(&[
                    0xAB, 0x11, 0x00, 0x09, 0xE4, 0x6D, 0x05, 0x08, 0x10, 0x32, 0x9E, 0x98, 0x00,
                    0x01, 0x6D,
                ]),
            ),
            (
                "temperature deleted",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0xD5, 0x17, 0x05, 0x08, 0x30]),
            ),
            (
                "oxygen batch",
                notified(&[
                    0xAB, 0x11, 0x00, 0x0F, 0xF7, 0x0D, 0x05, 0x09, 0x10, 0x32, 0x9E, 0x98, 0x00,
                    0x61, 0x00, 0x32, 0x9E, 0xA6, 0x10, 0xFF, 0x00,
                ]),
            ),
            (
                "oxygen deleted",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x45, 0x16, 0x05, 0x09, 0x30]),
            ),
            (
                "no more oxygen",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x9D, 0x17, 0x05, 0x09, 0x10]),
            ),
            (
                "stress batch of two",
                notified(&[
                    0xAB, 0x11, 0x00, 0x0F, 0xF6, 0x66, 0x05, 0x0D, 0x10, 0x32, 0x9E, 0x98, 0x00,
                    0x2D, 0x00, 0x32, 0x9E, 0xA6, 0x10, 0x65, 0x00,
                ]),
            ),
            (
                "stress deleted",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x85, 0x14, 0x05, 0x0D, 0x30]),
            ),
            (
                "no more stress",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x5D, 0x15, 0x05, 0x0D, 0x10]),
            ),
            (
                "heart rate variability batch of two",
                notified(&[
                    0xAB, 0x11, 0x00, 0x0F, 0xE1, 0x8C, 0x05, 0x0A, 0x10, 0x32, 0x9E, 0x98, 0x00,
                    0x30, 0x37, 0x32, 0x9E, 0xA6, 0x10, 0x00, 0x37,
                ]),
            ),
            (
                "heart rate variability deleted",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0xB5, 0x16, 0x05, 0x0A, 0x30]),
            ),
            (
                "no more heart rate variability",
                notified(&[0xAB, 0x11, 0x00, 0x03, 0x6D, 0x17, 0x05, 0x0A, 0x10]),
            ),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = SmaSession::new(NEW_WATCH);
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

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    #[test]
    fn conversation_acknowledges_the_joined_device_info_then_sets_the_time_zone() {
        assert_eq!(
            progress_after("device info end").map(|progress| progress.requests),
            Some(vec![write(&DEVICE_INFO_ACK), write(&TIME_ZONE_INDIA)])
        );
    }

    #[test]
    fn conversation_reads_activity_again_after_deleting_a_batch_of_two() {
        assert_eq!(
            progress_after("activity deleted").map(|progress| progress.requests),
            Some(vec![write(&ACTIVITY_READ)])
        );
    }

    #[test]
    fn conversation_reads_sleep_after_activity() {
        assert_eq!(
            progress_after("last activity deleted").map(|progress| progress.requests),
            Some(vec![write(&SLEEP_READ)])
        );
    }

    #[test]
    fn conversation_reads_temperature_after_blood_pressure() {
        assert_eq!(
            progress_after("no blood pressure").map(|progress| progress.requests),
            Some(vec![write(&TEMPERATURE_READ)])
        );
    }

    #[test]
    fn conversation_ignores_what_no_step_waits_for() {
        let ignored = [
            "subscribed",
            "written",
            "device info start",
            "heart rate nack",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_reads_stress_after_oxygen() {
        assert_eq!(
            progress_after("no more oxygen").map(|progress| progress.requests),
            Some(vec![write(&STRESS_READ)])
        );
    }

    #[test]
    fn conversation_reads_heart_rate_variability_after_stress() {
        assert_eq!(
            progress_after("no more stress").map(|progress| progress.requests),
            Some(vec![write(&HEART_RATE_VARIABILITY_READ)])
        );
    }

    #[test]
    fn conversation_finishes_on_an_empty_heart_rate_variability_batch() {
        assert_eq!(
            progress_after("no more heart rate variability")
                .map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn conversation_turns_every_batch_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let sleep = Measurement::Sleep;

        assert_eq!(
            samples,
            Ok(vec![
                sample(MIDNIGHT, SEVEN_AM, Measurement::StepCount(1_000)),
                sample(MIDNIGHT, SEVEN_AM, Measurement::Distance { meters: 800 }),
                sample(
                    MIDNIGHT,
                    SEVEN_AM,
                    Measurement::ActiveEnergy { joules: 104600 }
                ),
                sample(SEVEN_AM, EIGHT_AM, Measurement::StepCount(200)),
                sample(SEVEN_AM, EIGHT_AM, Measurement::Distance { meters: 150 }),
                sample(
                    SEVEN_AM,
                    EIGHT_AM,
                    Measurement::ActiveEnergy { joules: 23012 }
                ),
                sample(EIGHT_AM, NINE_AM, Measurement::StepCount(300)),
                sample(EIGHT_AM, NINE_AM, Measurement::Distance { meters: 250 }),
                sample(
                    EIGHT_AM,
                    NINE_AM,
                    Measurement::ActiveEnergy { joules: 28033 }
                ),
                sample(1_795_887_000, 1_795_887_900, sleep(SleepStage::Light)),
                sample(1_795_887_900, 1_795_897_800, sleep(SleepStage::Deep)),
                sample(1_795_897_800, 1_795_908_600, sleep(SleepStage::Light)),
                sample(1_795_908_600, 1_795_908_660, sleep(SleepStage::Awake)),
                sample(EIGHT_AM, EIGHT_AM, Measurement::HeartRate { bpm: 72 }),
                sample(
                    EIGHT_AM,
                    EIGHT_AM,
                    Measurement::SkinTemperature { deci_celsius: 365 }
                ),
                sample(
                    EIGHT_AM,
                    EIGHT_AM,
                    Measurement::OxygenSaturation { percent: 97 }
                ),
                sample(EIGHT_AM, EIGHT_AM, Measurement::Stress { score: 45 }),
                sample(
                    EIGHT_AM,
                    EIGHT_AM,
                    Measurement::HeartRateVariability { milliseconds: 48 }
                ),
            ])
        );
    }
}
