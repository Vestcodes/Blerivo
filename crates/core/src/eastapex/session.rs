use super::Error;
use super::commands::{
    BindingState, HourSystem, bind_request, check_features_reply, decode_respond,
    decode_watch_info, features_request, set_time_request, watch_info_request,
};
use super::events::{WatchEvent, decode_event};
use super::frame::Frame;
use super::link::{COMMANDS, Channel, EVENTS, HISTORY, Link, OTA_CONTROL};
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError};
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

/// One EastApex history sync: set the clock, read the features and watch info, and bind an unbound watch.
pub struct EastApexSession {
    config: SessionConfig,
    link: Link,
    step: Step,
}

enum Step {
    AwaitingServices,
    SettingClock,
    ReadingFeatures,
    ReadingWatchInfo,
    Binding,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl EastApexSession {
    pub fn new(config: SessionConfig) -> Self {
        EastApexSession {
            config,
            link: Link::new(),
            step: Step::AwaitingServices,
        }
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
        match channel {
            Channel::Commands => self.take_reply(step, frame),
            Channel::Events => self.take_event(step, frame),
            Channel::History => unchanged(step),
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
            Step::Binding => on_answer(frame, decode_respond, step, |()| self.bound()),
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
            BindingState::Bound | BindingState::Other(_) => self.bound(),
        }
    }

    fn bound(&self) -> Advance {
        Ok((Step::Finished, finished()))
    }

    fn take_event(&mut self, step: Step, frame: &Frame) -> Advance {
        match decode_event(frame)? {
            WatchEvent::MtuReported(piece_size) => {
                self.link.resize(piece_size);
                unchanged(step)
            }
            _ => unchanged(step),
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
}

/// Moves on with the decoded reply, or stays at `waiting` when the frame carries another command.
fn on_answer<T>(
    frame: &Frame,
    decode: fn(&Frame) -> Result<T, Error>,
    waiting: Step,
    next: impl FnOnce(T) -> Advance,
) -> Advance {
    match decode(frame) {
        Ok(reply) => next(reply),
        Err(Error::UnexpectedCommand { .. }) => unchanged(waiting),
        Err(error) => Err(error.into()),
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
    fn does_not_bind_a_bound_watch() {
        let mut session = session_reading_watch_info();

        assert_eq!(
            session
                .handle(reply(&BOUND_WATCH_INFO))
                .ok()
                .map(|progress| progress.finished),
            Some(true)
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
}
