use super::Error;
use super::bind::{
    WatchToken, bind_check_command, bind_result_command, decode_bind_check, decode_verify_result,
    verify_user_number_command,
};
use super::link::{COMMANDS, Link, REPLIES, Received, apricot_characteristic};
use super::sewear::{
    decode_binding_status, decode_packet_size, inquiry_binding_status_command, mtu_request_command,
    set_time_command,
};
use crate::session::{
    Characteristic, Event, Progress, Request, SavedState, Session, SessionError, Uuid,
};
use crate::time::{LocalDateTime, UtcOffset};

const SPORT_RECORDS: Characteristic = apricot_characteristic(0x1618_6F03);
const UPLOAD_CONTROL: Characteristic = apricot_characteristic(0x1618_6F04);
const VOICE: Characteristic = apricot_characteristic(0x1618_6F05);
const BASE_NOTIFY: Characteristic = sig_characteristic(0x0001, 0x0003);
const BIG_FILE: Characteristic = sig_characteristic(0x2001, 0x2003);
const ECG: Characteristic = sig_characteristic(0x3E01, 0x3E03);
const PPG: Characteristic = sig_characteristic(0x2C01, 0x2C03);
const THEME: Characteristic = sig_characteristic(0x1601, 0x1603);
const PRODUCTION: Characteristic = sig_characteristic(0xAA01, 0xAA03);
const REQUIRED_CHARACTERISTICS: [Characteristic; 2] = [REPLIES, COMMANDS];
/// The vendor enables notifications on each of these the watch has, in this order.
const SUBSCRIPTION_ORDER: [Characteristic; 11] = [
    REPLIES,
    COMMANDS,
    SPORT_RECORDS,
    UPLOAD_CONTROL,
    VOICE,
    BASE_NOTIFY,
    BIG_FILE,
    ECG,
    PPG,
    THEME,
    PRODUCTION,
];

const fn sig_characteristic(service: u16, uuid: u16) -> Characteristic {
    Characteristic {
        service: Uuid::short(service),
        uuid: Uuid::short(uuid),
    }
}

/// Whether this phone has bound the watch before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pairing {
    /// Bound before: the token `WatchToken::from_saved_state` read back, which the watch verifies.
    Bound(WatchToken),
    /// Never bound: the wearer confirms on the watch, which then keeps this token the app made for the bind.
    Unbound(WatchToken),
}

impl Pairing {
    fn token(&self) -> &WatchToken {
        match self {
            Pairing::Bound(token) | Pairing::Unbound(token) => token,
        }
    }
}

/// What the phone knows before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, sent with the clock in quarter hours.
    pub offset: UtcOffset,
    pub pairing: Pairing,
}

/// One ZH Apricot sync: agree the packet size, verify the token or bind, then set the clock.
pub struct ZhApricotSession {
    config: SessionConfig,
    link: Link,
    step: Step,
    bound_token: Option<WatchToken>,
}

enum Step {
    AwaitingServices,
    ExchangingMtu,
    AskingBindingStatus,
    VerifyingToken,
    CheckingBind,
    StoringToken,
    SettingClock,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl ZhApricotSession {
    pub fn new(config: SessionConfig) -> Self {
        ZhApricotSession {
            config,
            link: Link::new(),
            step: Step::AwaitingServices,
            bound_token: None,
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
                    characteristic: COMMANDS,
                    value,
                },
            ) => self.take_control(step, &value),
            (
                step,
                Event::Notified {
                    characteristic: REPLIES,
                    value,
                },
            ) => self.take_reply_packet(step, &value),
            (step, _) => unchanged(step),
        }
    }

    fn connect(&mut self, characteristics: &[Characteristic]) -> Advance {
        for required in REQUIRED_CHARACTERISTICS {
            require(characteristics, required)?;
        }
        let subscriptions = SUBSCRIPTION_ORDER
            .into_iter()
            .filter(|characteristic| characteristics.contains(characteristic))
            .map(Request::Subscribe);
        let mtu_request = self.link.send(&mtu_request_command())?;
        let requests = subscriptions.chain(mtu_request).collect();
        Ok((Step::ExchangingMtu, requesting(requests)))
    }

    fn take_control(&mut self, step: Step, frame: &[u8]) -> Advance {
        let requests = self.link.take_control(frame);
        let (step, progress) = if self.link.is_idle() {
            self.drained(step)?
        } else {
            (step, Progress::default())
        };
        Ok((step, preceded_by(requests, progress)))
    }

    /// A step that ends on a command without a reply moves on once the watch is done with it.
    fn drained(&mut self, step: Step) -> Advance {
        match step {
            Step::StoringToken => {
                self.bound_token = Some(self.config.pairing.token().clone());
                self.set_clock()
            }
            Step::SettingClock => Ok((Step::Finished, finished())),
            step => unchanged(step),
        }
    }

    fn take_reply_packet(&mut self, step: Step, packet: &[u8]) -> Advance {
        let Received { requests, reply } = self.link.take_reply_packet(packet);
        let (step, progress) = match reply {
            Some(sewear) => self.take_reply(step, &sewear)?,
            None => (step, Progress::default()),
        };
        Ok((step, preceded_by(requests, progress)))
    }

    fn take_reply(&mut self, step: Step, sewear: &[u8]) -> Advance {
        match step {
            Step::ExchangingMtu => self.exchanged_mtu(sewear),
            Step::AskingBindingStatus => self.read_binding_status(sewear),
            Step::VerifyingToken => self.verified(sewear),
            Step::CheckingBind => self.bind_checked(sewear),
            step => unchanged(step),
        }
    }

    fn exchanged_mtu(&mut self, sewear: &[u8]) -> Advance {
        let Some(packet_size) = answering(decode_packet_size(sewear))? else {
            return unchanged(Step::ExchangingMtu);
        };
        self.link.adopt_packet_size(packet_size);
        self.send(Step::AskingBindingStatus, &inquiry_binding_status_command())
    }

    fn read_binding_status(&mut self, sewear: &[u8]) -> Advance {
        let Some(watch_bound) = answering(decode_binding_status(sewear))? else {
            return unchanged(Step::AskingBindingStatus);
        };
        match (self.config.pairing.clone(), watch_bound) {
            (Pairing::Bound(token), true) => {
                self.send(Step::VerifyingToken, &verify_user_number_command(&token))
            }
            (Pairing::Bound(_), false) => Err(Error::WatchUnbound.into()),
            (Pairing::Unbound(_), false) => {
                let requests = self.link.send_done_once_written(&bind_check_command())?;
                Ok((Step::CheckingBind, requesting(requests)))
            }
            (Pairing::Unbound(_), true) => Err(Error::AlreadyBound.into()),
        }
    }

    fn verified(&mut self, sewear: &[u8]) -> Advance {
        let Some(token_held) = answering(decode_verify_result(sewear))? else {
            return unchanged(Step::VerifyingToken);
        };
        if token_held {
            self.bound_token = Some(self.config.pairing.token().clone());
            self.set_clock()
        } else {
            Err(Error::TokenRejected.into())
        }
    }

    /// The wearer answers on the watch, so the app's timeout must leave them time.
    fn bind_checked(&mut self, sewear: &[u8]) -> Advance {
        let Some(accepted) = answering(decode_bind_check(sewear))? else {
            return unchanged(Step::CheckingBind);
        };
        if accepted {
            let command = bind_result_command(self.config.pairing.token());
            self.send(Step::StoringToken, &command)
        } else {
            Err(Error::BindRefused.into())
        }
    }

    fn set_clock(&mut self) -> Advance {
        let now = self
            .config
            .now
            .instant(self.config.offset)
            .ok_or(Error::ClockOutOfRange)?;
        self.send(
            Step::SettingClock,
            &set_time_command(now, self.config.offset),
        )
    }

    fn send(&mut self, step: Step, sewear: &[u8]) -> Advance {
        Ok((step, requesting(self.link.send(sewear)?)))
    }
}

impl Session for ZhApricotSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    fn saved_state(&self) -> Option<SavedState> {
        self.bound_token.as_ref().map(WatchToken::to_saved_state)
    }
}

/// A reply to another command is nothing the step waits for.
fn answering<T>(decoded: Result<T, Error>) -> Result<Option<T>, Error> {
    match decoded {
        Ok(value) => Ok(Some(value)),
        Err(Error::UnexpectedCommand { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn require(characteristics: &[Characteristic], required: Characteristic) -> Result<(), Error> {
    characteristics
        .contains(&required)
        .then_some(())
        .ok_or(Error::MissingCharacteristic(required))
}

fn preceded_by(requests: Vec<Request>, progress: Progress) -> Progress {
    Progress {
        requests: requests.into_iter().chain(progress.requests).collect(),
        ..progress
    }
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

    const READY: [u8; 6] = [0x00, 0x00, 0x01, 0x01, 0x00, 0x00];
    const DONE: [u8; 6] = [0x00, 0x00, 0x01, 0x03, 0x00, 0x00];
    const ONE_PACKET: [u8; 6] = [0x00, 0x00, 0x00, 0x00, 0x01, 0x00];
    const MTU_23: [u8; 4] = [0x08, 0x00, 0x10, 0x17];
    const WATCH_BOUND: [u8; 6] = [0x08, 0x10, 0x1A, 0x02, 0x08, 0x01];
    const WATCH_UNBOUND: [u8; 4] = [0x08, 0x10, 0x1A, 0x00];
    const TOKEN_HELD: [u8; 10] = [0x08, 0x13, 0x1A, 0x06, 0x3A, 0x04, 0x08, 0x01, 0x10, 0x01];
    const TOKEN_REJECTED: [u8; 10] = [0x08, 0x13, 0x1A, 0x06, 0x3A, 0x04, 0x08, 0x00, 0x10, 0x01];
    const BIND_ACCEPTED: [u8; 29] = [
        0x08, 0x11, 0x1A, 0x19, 0x12, 0x17, 0x08, 0x01, 0x18, 0x00, 0x2A, 0x11, 0x43, 0x30, 0x3A,
        0x46, 0x46, 0x3A, 0x45, 0x45, 0x3A, 0x30, 0x30, 0x3A, 0x30, 0x30, 0x3A, 0x30, 0x31,
    ];
    const BIND_REFUSED_BY_WEARER: [u8; 8] = [0x08, 0x11, 0x1A, 0x04, 0x12, 0x02, 0x08, 0x00];
    const SET_TIME_PACKET: [u8; 16] = [
        0x01, 0x00, 0x08, 0x30, 0x2A, 0x0A, 0x0A, 0x08, 0x08, 0xC8, 0xD4, 0xAE, 0xD8, 0x06, 0x10,
        0x2C,
    ];
    const TOKEN: &str = "c4e1f24217";
    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };

    fn token() -> WatchToken {
        WatchToken::new(TOKEN.to_owned())
    }

    fn config(pairing: Pairing) -> SessionConfig {
        SessionConfig {
            now: NOVEMBER_29_2026_10_AM,
            offset: UtcOffset { minutes: 330 },
            pairing,
        }
    }

    fn bound() -> SessionConfig {
        config(Pairing::Bound(token()))
    }

    fn unbound() -> SessionConfig {
        config(Pairing::Unbound(token()))
    }

    fn command(value: &[u8]) -> Request {
        Request::Write {
            characteristic: COMMANDS,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn reply_ack(value: &[u8]) -> Request {
        Request::Write {
            characteristic: REPLIES,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn notified(characteristic: Characteristic, value: &[u8]) -> Event {
        Event::Notified {
            characteristic,
            value: value.to_vec(),
        }
    }

    /// The watch is ready for the command in flight, then done with it.
    fn delivered() -> Vec<Event> {
        vec![notified(COMMANDS, &READY), notified(COMMANDS, &DONE)]
    }

    /// A reply small enough for one packet behind its count header.
    fn reply(sewear: &[u8]) -> Vec<Event> {
        let packet: Vec<u8> = [0x01, 0x00].iter().chain(sewear).copied().collect();
        vec![notified(REPLIES, &ONE_PACKET), notified(REPLIES, &packet)]
    }

    fn connected() -> Vec<Event> {
        vec![Event::Connected {
            characteristics: vec![REPLIES, COMMANDS],
        }]
    }

    /// Connected, the MTU and binding status agreed, and the watch done with each command.
    fn told_bound(watch_bound: &[u8]) -> Vec<Event> {
        [
            connected(),
            delivered(),
            reply(&MTU_23),
            delivered(),
            reply(watch_bound),
        ]
        .concat()
    }

    fn bind_accepted() -> Vec<Event> {
        [
            told_bound(&WATCH_UNBOUND),
            vec![notified(COMMANDS, &READY)],
            reply(&BIND_ACCEPTED),
        ]
        .concat()
    }

    /// Plays the events; the result is the last event's progress or the first error.
    fn play(session: &mut ZhApricotSession, events: Vec<Event>) -> Result<Progress, SessionError> {
        events
            .into_iter()
            .try_fold(Progress::default(), |_, event| session.handle(event))
    }

    fn last_progress(config: SessionConfig, events: Vec<Event>) -> Option<Progress> {
        play(&mut ZhApricotSession::new(config), events).ok()
    }

    fn error(config: SessionConfig, events: Vec<Event>) -> Option<Error> {
        play(&mut ZhApricotSession::new(config), events)
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    fn saved_state_after(config: SessionConfig, events: Vec<Event>) -> Option<SavedState> {
        let mut session = ZhApricotSession::new(config);
        let _ = play(&mut session, events);
        session.saved_state()
    }

    #[test]
    fn rejects_a_watch_without_the_6f02_command_characteristic() {
        let events = vec![Event::Connected {
            characteristics: vec![REPLIES],
        }];

        assert_eq!(
            error(bound(), events),
            Some(Error::MissingCharacteristic(COMMANDS))
        );
    }

    #[test]
    fn subscribes_in_the_vendor_order_then_announces_the_mtu_request() {
        let events = vec![Event::Connected {
            characteristics: vec![
                PRODUCTION,
                ECG,
                BASE_NOTIFY,
                SPORT_RECORDS,
                COMMANDS,
                REPLIES,
            ],
        }];

        assert_eq!(
            last_progress(bound(), events).map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(REPLIES),
                Request::Subscribe(COMMANDS),
                Request::Subscribe(SPORT_RECORDS),
                Request::Subscribe(BASE_NOTIFY),
                Request::Subscribe(ECG),
                Request::Subscribe(PRODUCTION),
                command(&ONE_PACKET),
            ])
        );
    }

    #[test]
    fn writes_the_mtu_request_once_the_watch_is_ready() {
        let events = [connected(), vec![notified(COMMANDS, &READY)]].concat();

        assert_eq!(
            last_progress(bound(), events).map(|progress| progress.requests),
            Some(vec![command(&[
                0x01, 0x00, 0x08, 0x00, 0x9A, 0x06, 0x02, 0x20, 0x00
            ])])
        );
    }

    #[test]
    fn asks_whether_the_watch_is_bound_once_the_mtu_is_agreed() {
        let events = [
            connected(),
            delivered(),
            reply(&MTU_23),
            vec![notified(COMMANDS, &READY)],
        ]
        .concat();

        assert_eq!(
            last_progress(bound(), events).map(|progress| progress.requests),
            Some(vec![command(&[0x01, 0x00, 0x08, 0x10])])
        );
    }

    #[test]
    fn verifies_the_stored_token_when_the_watch_is_bound() {
        let events = [told_bound(&WATCH_BOUND), vec![notified(COMMANDS, &READY)]].concat();

        assert_eq!(
            last_progress(bound(), events).map(|progress| progress.requests),
            Some(vec![command(&[
                0x01, 0x00, 0x08, 0x13, 0x1A, 0x0C, 0x32, 0x0A, 0x63, 0x34, 0x65, 0x31, 0x66, 0x32,
                0x34, 0x32, 0x31, 0x37
            ])])
        );
    }

    #[test]
    fn sets_the_clock_once_the_watch_holds_the_token() {
        let events = [
            told_bound(&WATCH_BOUND),
            delivered(),
            reply(&TOKEN_HELD),
            vec![notified(COMMANDS, &READY)],
        ]
        .concat();

        assert_eq!(
            last_progress(bound(), events).map(|progress| progress.requests),
            Some(vec![command(&SET_TIME_PACKET)])
        );
    }

    #[test]
    fn keeps_the_token_once_the_watch_verifies_it() {
        let events = [told_bound(&WATCH_BOUND), delivered(), reply(&TOKEN_HELD)].concat();

        assert_eq!(
            saved_state_after(bound(), events),
            Some(token().to_saved_state())
        );
    }

    #[test]
    fn fails_when_the_watch_rejects_the_stored_token() {
        let events = [
            told_bound(&WATCH_BOUND),
            delivered(),
            reply(&TOKEN_REJECTED),
        ]
        .concat();

        assert_eq!(error(bound(), events), Some(Error::TokenRejected));
    }

    #[test]
    fn fails_when_the_watch_lost_the_bind_of_a_stored_token() {
        assert_eq!(
            error(bound(), told_bound(&WATCH_UNBOUND)),
            Some(Error::WatchUnbound)
        );
    }

    #[test]
    fn fails_when_a_new_bind_finds_the_watch_bound() {
        assert_eq!(
            error(unbound(), told_bound(&WATCH_BOUND)),
            Some(Error::AlreadyBound)
        );
    }

    #[test]
    fn asks_the_wearer_to_confirm_a_new_bind() {
        let events = [told_bound(&WATCH_UNBOUND), vec![notified(COMMANDS, &READY)]].concat();

        assert_eq!(
            last_progress(unbound(), events).map(|progress| progress.requests),
            Some(vec![command(&[
                0x01, 0x00, 0x08, 0x11, 0x1A, 0x04, 0x12, 0x02, 0x08, 0x01
            ])])
        );
    }

    #[test]
    fn fails_when_the_wearer_refuses_the_bind() {
        let events = [
            told_bound(&WATCH_UNBOUND),
            vec![notified(COMMANDS, &READY)],
            reply(&BIND_REFUSED_BY_WEARER),
        ]
        .concat();

        assert_eq!(error(unbound(), events), Some(Error::BindRefused));
    }

    #[test]
    fn cuts_the_bind_result_to_the_agreed_packet_size() {
        let events = [bind_accepted(), vec![notified(COMMANDS, &READY)]].concat();

        assert_eq!(
            last_progress(unbound(), events).map(|progress| progress.requests),
            Some(vec![
                command(&[
                    0x01, 0x00, 0x08, 0x12, 0x1A, 0x12, 0x1A, 0x10, 0x08, 0x00, 0x12, 0x0A, 0x63,
                    0x34, 0x65, 0x31, 0x66, 0x32, 0x34, 0x32
                ]),
                command(&[0x02, 0x00, 0x31, 0x37, 0x18, 0x00]),
            ])
        );
    }

    #[test]
    fn keeps_no_token_before_the_watch_is_done_with_the_bind_result() {
        let events = [bind_accepted(), vec![notified(COMMANDS, &READY)]].concat();

        assert_eq!(saved_state_after(unbound(), events), None);
    }

    #[test]
    fn keeps_the_token_once_the_watch_is_done_with_the_bind_result() {
        let events = [bind_accepted(), delivered()].concat();

        assert_eq!(
            saved_state_after(unbound(), events),
            Some(token().to_saved_state())
        );
    }

    #[test]
    fn sets_the_clock_once_the_bind_is_stored() {
        let events = [
            bind_accepted(),
            delivered(),
            vec![notified(COMMANDS, &READY)],
        ]
        .concat();

        assert_eq!(
            last_progress(unbound(), events).map(|progress| progress.requests),
            Some(vec![command(&SET_TIME_PACKET)])
        );
    }

    #[test]
    fn fails_when_the_phone_clock_is_before_1970() {
        let config = SessionConfig {
            now: LocalDateTime {
                year: 1969,
                ..NOVEMBER_29_2026_10_AM
            },
            ..bound()
        };
        let events = [told_bound(&WATCH_BOUND), delivered(), reply(&TOKEN_HELD)].concat();

        assert_eq!(error(config, events), Some(Error::ClockOutOfRange));
    }

    #[test]
    fn ignores_a_reply_to_another_command() {
        let events = [connected(), delivered(), reply(&[0x08, 0x21])].concat();

        assert_eq!(
            last_progress(bound(), events).map(|progress| progress.requests),
            Some(vec![reply_ack(&[0x00, 0x00, 0x01, 0x00, 0x00, 0x00])])
        );
    }

    #[test]
    fn finishes_once_the_watch_is_done_with_the_clock() {
        let events = [
            told_bound(&WATCH_BOUND),
            delivered(),
            reply(&TOKEN_HELD),
            delivered(),
        ]
        .concat();

        assert_eq!(
            last_progress(bound(), events),
            Some(Progress {
                finished: true,
                ..Progress::default()
            })
        );
    }
}
