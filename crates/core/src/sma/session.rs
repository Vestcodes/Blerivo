use super::Error;
use super::commands::{
    BoundWatch, DeviceId, decode_bound_watch, decode_status, identity_create_request,
    is_acknowledged_push, is_device_info, session_create_request, set_time_request,
    set_time_zone_request,
};
use super::frame::{Frame, FrameAssembler};
use super::link::Link;
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError, Uuid};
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

/// What the phone knows before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now: the watch's time zone and the base of its record times.
    pub offset: UtcOffset,
    pub pairing: Pairing,
}

/// One SMA session: subscribe, raise the MTU, bind or log in, then set the time zone and the time.
pub struct SmaSession {
    config: SessionConfig,
    replies: FrameAssembler,
    step: Step,
    bound_watch: Option<BoundWatch>,
}

enum Step {
    AwaitingServices,
    ExchangingMtu,
    Binding(Link),
    LoggingIn(Link),
    SettingTimeZone(Link),
    SettingTime(Link),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl SmaSession {
    pub fn new(config: SessionConfig) -> Self {
        SmaSession {
            config,
            replies: FrameAssembler::default(),
            step: Step::AwaitingServices,
            bound_watch: None,
        }
    }

    /// What this session's bind returned; the app keeps it to log in next time.
    pub fn bound_watch(&self) -> Option<&BoundWatch> {
        self.bound_watch.as_ref()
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
                Ok((Step::LoggingIn(link), requesting(requests)))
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
            Step::LoggingIn(link) if link.is_answered_by(frame) && !frame.is_nack => {
                decode_status(&frame.payload)?;
                self.set_time_zone(link)
            }
            Step::SettingTimeZone(link) if link.is_answered_by(frame) => self.set_time(link),
            Step::SettingTime(link) if link.is_answered_by(frame) => {
                Ok((Step::Finished, finished()))
            }
            step => unchanged(step),
        }
    }

    fn bound(&mut self, link: Link, device_info: &Frame) -> Advance {
        self.bound_watch = Some(decode_bound_watch(&device_info.payload)?);
        self.set_time_zone(link)
    }

    fn set_time_zone(&self, mut link: Link) -> Advance {
        let requests = link.request(set_time_zone_request(self.config.offset)?);
        Ok((Step::SettingTimeZone(link), requesting(requests)))
    }

    fn set_time(&self, mut link: Link) -> Advance {
        let requests = link.request(set_time_request(self.config.now)?);
        Ok((Step::SettingTime(link), requesting(requests)))
    }
}

impl Session for SmaSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

impl Step {
    fn link(&self) -> Option<&Link> {
        match self {
            Step::Binding(link)
            | Step::LoggingIn(link)
            | Step::SettingTimeZone(link)
            | Step::SettingTime(link) => Some(link),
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
    };
    const BIND_ID_1: [u8; 13] = [
        0xAB, 0x01, 0x00, 0x07, 0xD6, 0x72, 0x03, 0x01, 0x20, 0x00, 0x00, 0x00, 0x01,
    ];
    const LOGIN_ID_1: [u8; 13] = [
        0xAB, 0x01, 0x00, 0x07, 0xE5, 0x72, 0x03, 0x02, 0x20, 0x00, 0x00, 0x00, 0x01,
    ];
    const BIND_ACCEPTED: [u8; 10] = [0xAB, 0x11, 0x00, 0x04, 0x44, 0x48, 0x03, 0x01, 0x20, 0x00];
    const BIND_REFUSED: [u8; 10] = [0xAB, 0x11, 0x00, 0x04, 0x85, 0xC9, 0x03, 0x01, 0x20, 0x02];
    const DEVICE_INFO: [u8; 30] = [
        0xAB, 0x01, 0x00, 0x18, 0x31, 0x29, 0x03, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x05,
        0x02, 0x05, 0x03, 0x05, 0x04, 0x05, 0x05, 0x05, 0x08, 0x05, 0x09, 0x00, 0x52, 0x39, 0x00,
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

    fn bound_watch() -> BoundWatch {
        BoundWatch {
            device_id: DeviceId(1),
            data_keys: vec![0x0502, 0x0503],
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
    fn acknowledges_the_device_info_then_sets_the_time_zone() {
        let mut session = session_after_mtu(NEW_WATCH);
        let _ = session.handle(notified(&BIND_ACCEPTED));

        assert_eq!(
            requests_after(&mut session, &DEVICE_INFO),
            Some(vec![write(&DEVICE_INFO_ACK), write(&TIME_ZONE_INDIA)])
        );
    }

    #[test]
    fn keeps_what_the_bind_returned() {
        let mut session = session_after_mtu(NEW_WATCH);
        let _ = session.handle(notified(&DEVICE_INFO));

        assert_eq!(
            session.bound_watch().map(|watch| watch.data_keys.len()),
            Some(6)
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
    fn finishes_once_the_time_is_set() {
        let mut session = session_after_mtu(returning_watch());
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
}
