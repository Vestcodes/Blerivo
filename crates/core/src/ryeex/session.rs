use std::collections::VecDeque;

use super::calls::{MessageSessions, PendingReply, answer_to};
use super::link::{Link, OPEN_CHANNEL, RC4_CHANNEL, Received, VOICE_STREAM};
use super::{
    BindAck, Channel, Cmd, DeviceStatus, Error, LoginKey, MacAddress, Message, MessageKind,
    Request as Command, TimeParam, Token, bind_ack_start, bind_succeeded, check_register_answer,
    decode_bind_ack_result, decode_device_status, get_device_credential, get_device_info,
    get_device_run_state, get_device_status, login_session_start, register_session_end,
    register_session_start, register_token, set_phone_app_info, set_time_param,
};
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError, Uuid};
use crate::time::{LocalDateTime, UtcOffset};

const MI_SERVICE: u16 = 0xFE95;
const MI_TOKEN: Characteristic = mi_characteristic(0x0001);
const MI_EVENT: Characteristic = mi_characteristic(0x0010);
const REQUIRED_CHARACTERISTICS: [Characteristic; 4] =
    [OPEN_CHANNEL, RC4_CHANNEL, MI_TOKEN, MI_EVENT];
const SUBSCRIPTION_ORDER: [Characteristic; 3] = [OPEN_CHANNEL, RC4_CHANNEL, VOICE_STREAM];
const REQUESTED_MTU: u16 = 247;
const SECONDS_PER_MINUTE: i32 = 60;

const fn mi_characteristic(uuid: u16) -> Characteristic {
    Characteristic {
        service: Uuid::short(MI_SERVICE),
        uuid: Uuid::short(uuid),
    }
}

/// What the phone knows before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, daylight saving included.
    pub offset: UtcOffset,
    pub zone: PhoneZone,
    pub pairing: Pairing,
}

/// The phone's time zone as the clock push names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneZone {
    /// The IANA id, such as `Asia/Kolkata`; the watch takes up to 32 bytes.
    pub id: String,
    pub daylight_saving: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pairing {
    /// Bound before: the token `from_saved_state` read back, which every login proves.
    Bound(Token),
    /// Never bound: the session binds once the user confirms on the watch, which the vendor app waits 19 s for.
    Unbound(NewBind),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBind {
    pub address: MacAddress,
    /// Twelve random bytes the app draws; the vendor app takes them from an MD5 of the time and a random number.
    pub token: Token,
}

impl Pairing {
    fn token(&self) -> &Token {
        match self {
            Pairing::Bound(token) => token,
            Pairing::Unbound(bind) => &bind.token,
        }
    }

    fn saved_token(&self) -> Option<Token> {
        match self {
            Pairing::Bound(token) => Some(token.clone()),
            Pairing::Unbound(_) => None,
        }
    }
}

impl SessionConfig {
    fn time_param(&self) -> Result<TimeParam, Error> {
        let now = self
            .now
            .instant(self.offset)
            .ok_or(Error::ClockOutOfRange)?;
        Ok(TimeParam {
            now,
            offset_seconds: i32::from(self.offset.minutes) * SECONDS_PER_MINUTE,
            daylight_saving: self.zone.daylight_saving,
            zone_id: self.zone.id.clone(),
        })
    }
}

/// One Ryeex Wear sync: read the status, log in with the stored token or bind, then set the clock.
pub struct RyeexSession {
    config: SessionConfig,
    link: Link,
    sessions: MessageSessions,
    pending: Option<PendingReply>,
    bound_token: Option<Token>,
    step: Step,
}

enum Step {
    AwaitingServices,
    ReadingStatus,
    ConfirmingBind(Binding),
    Registering(Binding),
    LoggingIn,
    ProvingLogin(LoginKey),
    Calling(VecDeque<Call>),
    Finished,
}

/// A new bind under way, with the uid the status gave for the bind result.
struct Binding {
    bind: NewBind,
    ryeex_uid: String,
}

/// The vendor app sends the bind result without waiting for its response.
enum Call {
    Answered(Command),
    Unanswered(Command),
}

type Advance = Result<(Step, Progress), SessionError>;

impl RyeexSession {
    pub fn new(config: SessionConfig) -> Self {
        RyeexSession {
            link: Link::new(config.pairing.token().clone()),
            bound_token: config.pairing.saved_token(),
            config,
            sessions: MessageSessions::new(),
            pending: None,
            step: Step::AwaitingServices,
        }
    }

    /// The token for the next login once the watch holds it; keep it with `to_saved_state`.
    pub fn bound_token(&self) -> Option<&Token> {
        self.bound_token.as_ref()
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                self.connect(&characteristics)
            }
            (step, Event::MtuChanged { mtu }) => {
                self.link.exchange_mtu(mtu);
                unchanged(step)
            }
            (
                step,
                Event::Notified {
                    characteristic: MI_TOKEN,
                    value,
                },
            ) => self.take_mi_value(step, &value),
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) => self.take_transfer_packet(step, characteristic, &value),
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
        let requests = std::iter::once(Request::RequestMtu { mtu: REQUESTED_MTU })
            .chain(subscriptions)
            .chain(self.call(&get_device_status())?)
            .collect();
        Ok((Step::ReadingStatus, requesting(requests)))
    }

    /// The Mi-IO values on 0x0001 answer the register or login write the current step made.
    fn take_mi_value(&mut self, step: Step, value: &[u8]) -> Advance {
        match step {
            Step::Registering(binding) => self.end_register(binding, value),
            Step::LoggingIn => self.prove_login(value),
            Step::ProvingLogin(key) => {
                key.check_ack(value)?;
                let calls = self.login_calls()?;
                self.call_next(calls)
            }
            step => unchanged(step),
        }
    }

    fn take_transfer_packet(
        &mut self,
        step: Step,
        characteristic: Characteristic,
        value: &[u8],
    ) -> Advance {
        let Received { requests, message } = self.link.receive(characteristic, value)?;
        let (step, progress) = match message {
            Some((channel, message)) => self.take_message(step, channel, message)?,
            None => (step, Progress::default()),
        };
        Ok((step, preceded_by(requests, progress)))
    }

    fn take_message(&mut self, step: Step, channel: Channel, message: Message) -> Advance {
        match message.kind {
            MessageKind::Request => self.take_watch_request(step, channel, &message),
            MessageKind::Response(_) => self.take_response(step, message),
        }
    }

    fn take_watch_request(&mut self, step: Step, channel: Channel, request: &Message) -> Advance {
        match (step, request.cmd) {
            (Step::ConfirmingBind(binding), Cmd::APP_BIND_ACK_RESULT) => {
                self.confirmed(binding, decode_bind_ack_result(&request.value)?)
            }
            (step, _) => {
                let answer = answer_to(channel, request)
                    .map(|response| self.link.answer(channel, &response))
                    .transpose()?;
                Ok((step, requesting(answer.unwrap_or_default())))
            }
        }
    }

    fn take_response(&mut self, step: Step, response: Message) -> Advance {
        let reply = self
            .pending
            .as_mut()
            .map(|pending| pending.take(response))
            .transpose()?
            .flatten();
        match reply {
            Some(value) => {
                self.pending = None;
                self.take_reply(step, &value)
            }
            None => unchanged(step),
        }
    }

    /// In `ConfirmingBind` the reply is the bind start's, and the watch's own request decides.
    fn take_reply(&mut self, step: Step, value: &[u8]) -> Advance {
        match step {
            Step::ReadingStatus => self.read_status(&decode_device_status(value)?),
            Step::Calling(calls) => self.call_next(calls),
            step => unchanged(step),
        }
    }

    fn read_status(&mut self, status: &DeviceStatus) -> Advance {
        self.link.adopt(&status.limits);
        match (self.config.pairing.clone(), status.bound.ryeex) {
            (Pairing::Bound(_), true) => Ok((Step::LoggingIn, requesting(login_requests()))),
            (Pairing::Bound(_), false) => Err(Error::WatchUnbound.into()),
            (Pairing::Unbound(bind), false) => self.confirm_bind(Binding {
                bind,
                ryeex_uid: status.identity.ryeex_uid.clone(),
            }),
            (Pairing::Unbound(_), true) => Err(Error::AlreadyBound.into()),
        }
    }

    fn confirm_bind(&mut self, binding: Binding) -> Advance {
        let requests = self.call(&bind_ack_start())?;
        Ok((Step::ConfirmingBind(binding), requesting(requests)))
    }

    fn confirmed(&self, binding: Binding, ack: BindAck) -> Advance {
        match ack {
            BindAck::Confirmed => {
                let requests = register_requests(&binding.bind);
                Ok((Step::Registering(binding), requesting(requests)))
            }
            declined => Err(Error::BindDeclined(declined).into()),
        }
    }

    /// The vendor app keeps the token as soon as the watch proves it derived the register keys.
    fn end_register(&mut self, binding: Binding, answer: &[u8]) -> Advance {
        let Binding { bind, ryeex_uid } = binding;
        check_register_answer(bind.address, &bind.token, answer)?;
        let end = mi_write(MI_TOKEN, &register_session_end(&bind.token));
        self.bound_token = Some(bind.token);
        let calls = self.bind_calls(&ryeex_uid)?;
        let (step, progress) = self.call_next(calls)?;
        Ok((step, preceded_by(vec![end], progress)))
    }

    fn prove_login(&self, tick: &[u8]) -> Advance {
        let key = LoginKey::derive(self.config.pairing.token(), tick)?;
        let proof = mi_write(MI_TOKEN, &key.proof());
        Ok((Step::ProvingLogin(key), requesting(vec![proof])))
    }

    /// The vendor app's login steps but the user config read, as the clock takes the phone's zone.
    fn login_calls(&self) -> Result<VecDeque<Call>, Error> {
        Ok(VecDeque::from([
            Call::Answered(get_device_run_state()),
            Call::Answered(set_phone_app_info()),
            Call::Answered(get_device_info()),
            Call::Answered(set_time_param(&self.config.time_param()?)?),
        ]))
    }

    fn bind_calls(&self, ryeex_uid: &str) -> Result<VecDeque<Call>, Error> {
        Ok(VecDeque::from([
            Call::Answered(get_device_info()),
            Call::Answered(get_device_credential()),
            Call::Unanswered(bind_succeeded(ryeex_uid)),
            Call::Answered(set_phone_app_info()),
            Call::Answered(get_device_info()),
            Call::Answered(set_time_param(&self.config.time_param()?)?),
        ]))
    }

    fn call_next(&mut self, mut calls: VecDeque<Call>) -> Advance {
        match calls.pop_front() {
            Some(Call::Answered(command)) => {
                let requests = self.call(&command)?;
                Ok((Step::Calling(calls), requesting(requests)))
            }
            Some(Call::Unanswered(command)) => {
                let sent = self.link.send(&command, self.sessions.take())?;
                let (step, progress) = self.call_next(calls)?;
                Ok((step, preceded_by(sent, progress)))
            }
            None => Ok((Step::Finished, finished())),
        }
    }

    fn call(&mut self, command: &Command) -> Result<Vec<Request>, Error> {
        let session = self.sessions.take();
        self.pending = Some(PendingReply::new(command.cmd, session));
        self.link.send(command, session)
    }
}

impl Session for RyeexSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// Notifications on 0x0001 first, then the session word on 0x0010.
fn login_requests() -> Vec<Request> {
    vec![
        Request::Subscribe(MI_TOKEN),
        mi_write(MI_EVENT, &login_session_start()),
    ]
}

/// The register word on 0x0010 first, then notifications on 0x0001 and the sealed token.
fn register_requests(bind: &NewBind) -> Vec<Request> {
    vec![
        mi_write(MI_EVENT, &register_session_start()),
        Request::Subscribe(MI_TOKEN),
        mi_write(MI_TOKEN, &register_token(bind.address, &bind.token)),
    ]
}

fn mi_write(characteristic: Characteristic, value: &[u8]) -> Request {
    Request::Write {
        characteristic,
        value: value.to_vec(),
        with_response: true,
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

    const ADDRESS: MacAddress = MacAddress([0xC8, 0x0F, 0x10, 0x12, 0x34, 0x56]);
    const WATCH_CHUNK_LENGTH: usize = 18;
    const STATUS_BOUND: &str = concat!(
        "0801100518012a4a08011000180022420a02443110011801200028013000388020401e4a05312e302e35",
        "52024d315801580262025539680170f7017a024632800101880107900103980127a20104080108050246"
    );
    const STATUS_UNBOUND: &str = concat!(
        "0801100518012a4a08011000180022420a02443110011801200028003000388020401e4a05312e302e35",
        "52024d315801580262025539680170f7017a024632800101880107900103980127a20104080108053763"
    );
    const BIND_CONFIRMED: &str = "080110f5071889062208080110001a02080005d7";
    const BIND_CANCELLED: &str = "080110f5071889062208080110001a02080124c7";
    const REGISTER_ANSWER: &str = "afa4b60581041ab384b53611";
    const TICK: &str = "11223344";
    const LOGIN_ACK: &str = "424a0b21";
    const HEARTBEAT: &str = "6bfc97351886338d75e236d2f0199cab6e8fc452";
    const READY: &str = "00000101";
    const SUCCESS: &str = "00000100";
    const EIGHT_IN_INDIA: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 8,
        minute: 0,
        second: 0,
    };

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn token() -> Token {
        Token::from_bytes(&hex("000102030405060708090a0b")).unwrap()
    }

    fn config(pairing: Pairing) -> SessionConfig {
        SessionConfig {
            now: EIGHT_IN_INDIA,
            offset: UtcOffset { minutes: 330 },
            zone: PhoneZone {
                id: "Asia/Kolkata".to_string(),
                daylight_saving: false,
            },
            pairing,
        }
    }

    fn bound() -> SessionConfig {
        config(Pairing::Bound(token()))
    }

    fn unbound() -> SessionConfig {
        config(Pairing::Unbound(NewBind {
            address: ADDRESS,
            token: token(),
        }))
    }

    fn notified(characteristic: Characteristic, value: &str) -> Event {
        Event::Notified {
            characteristic,
            value: hex(value),
        }
    }

    fn lane_write(characteristic: Characteristic, value: &str) -> Request {
        Request::Write {
            characteristic,
            value: hex(value),
            with_response: false,
        }
    }

    fn requests(progress: Result<Progress, SessionError>) -> Option<Vec<Request>> {
        progress.ok().map(|progress| progress.requests)
    }

    fn error_of(progress: Result<Progress, SessionError>) -> Option<Error> {
        progress
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    fn connected(config: SessionConfig) -> RyeexSession {
        let mut session = RyeexSession::new(config);
        let _ = session.handle(Event::Connected {
            characteristics: vec![OPEN_CHANNEL, RC4_CHANNEL, MI_TOKEN, MI_EVENT],
        });
        session
    }

    fn acked(session: &mut RyeexSession, characteristic: Characteristic) {
        let _ = session.handle(notified(characteristic, READY));
        let _ = session.handle(notified(characteristic, SUCCESS));
    }

    /// The watch's side of one transfer: its cmd packet, then 18-byte data packets numbered from 1.
    fn watch_sends(
        session: &mut RyeexSession,
        characteristic: Characteristic,
        payload: &str,
    ) -> Result<Progress, SessionError> {
        let payload = hex(payload);
        let chunks: Vec<&[u8]> = payload.chunks(WATCH_CHUNK_LENGTH).collect();
        let total = u16::try_from(chunks.len()).unwrap_or_default();
        let command_packet = [&[0, 0, 0, 0][..], &total.to_le_bytes()].concat();
        let mut progress = session.handle(Event::Notified {
            characteristic,
            value: command_packet,
        })?;
        for (number, chunk) in (1u16..).zip(chunks) {
            progress = session.handle(Event::Notified {
                characteristic,
                value: [&number.to_le_bytes()[..], chunk].concat(),
            })?;
        }
        Ok(progress)
    }

    fn after_status(
        config: SessionConfig,
        status: &str,
    ) -> (RyeexSession, Result<Progress, SessionError>) {
        let mut session = connected(config);
        acked(&mut session, OPEN_CHANNEL);
        let progress = watch_sends(&mut session, OPEN_CHANNEL, status);
        (session, progress)
    }

    fn logging_in() -> RyeexSession {
        after_status(bound(), STATUS_BOUND).0
    }

    fn confirming() -> RyeexSession {
        let mut session = after_status(unbound(), STATUS_UNBOUND).0;
        acked(&mut session, OPEN_CHANNEL);
        session
    }

    fn registering() -> RyeexSession {
        let mut session = confirming();
        let _ = watch_sends(&mut session, OPEN_CHANNEL, BIND_CONFIRMED);
        session
    }

    fn logged_in(config: SessionConfig) -> (RyeexSession, Result<Progress, SessionError>) {
        let mut session = after_status(config, STATUS_BOUND).0;
        let _ = session.handle(notified(MI_TOKEN, TICK));
        let progress = session.handle(notified(MI_TOKEN, LOGIN_ACK));
        (session, progress)
    }

    /// Acks the app's call on 0xAA00, then plays the watch's RC4 response to it.
    fn answer_call(session: &mut RyeexSession, response: &str) -> Result<Progress, SessionError> {
        acked(session, RC4_CHANNEL);
        watch_sends(session, RC4_CHANNEL, response)
    }

    #[test]
    fn rejects_a_watch_without_the_mi_token_characteristic() {
        let mut session = RyeexSession::new(bound());
        let progress = session.handle(Event::Connected {
            characteristics: vec![OPEN_CHANNEL, RC4_CHANNEL, MI_EVENT],
        });

        assert_eq!(
            error_of(progress),
            Some(Error::MissingCharacteristic(MI_TOKEN))
        );
    }

    #[test]
    fn asks_the_mtu_subscribes_and_reads_the_status_skipping_the_voice_stream_it_lacks() {
        let mut session = RyeexSession::new(bound());
        let progress = session.handle(Event::Connected {
            characteristics: vec![MI_EVENT, MI_TOKEN, RC4_CHANNEL, OPEN_CHANNEL],
        });

        assert_eq!(
            requests(progress),
            Some(vec![
                Request::RequestMtu { mtu: 247 },
                Request::Subscribe(OPEN_CHANNEL),
                Request::Subscribe(RC4_CHANNEL),
                lane_write(OPEN_CHANNEL, "0000000001006400"),
            ])
        );
    }

    #[test]
    fn logs_in_once_the_status_shows_the_watch_bound() {
        assert_eq!(
            requests(after_status(bound(), STATUS_BOUND).1),
            Some(vec![
                lane_write(OPEN_CHANNEL, SUCCESS),
                Request::Subscribe(MI_TOKEN),
                mi_write(MI_EVENT, &hex("01bc43cd")),
            ])
        );
    }

    #[test]
    fn fails_when_the_watch_lost_the_bind_of_a_stored_token() {
        assert_eq!(
            error_of(after_status(bound(), STATUS_UNBOUND).1),
            Some(Error::WatchUnbound)
        );
    }

    #[test]
    fn fails_to_bind_a_watch_that_is_already_bound() {
        assert_eq!(
            error_of(after_status(unbound(), STATUS_BOUND).1),
            Some(Error::AlreadyBound)
        );
    }

    #[test]
    fn proves_the_login_with_the_tick() {
        assert_eq!(
            requests(logging_in().handle(notified(MI_TOKEN, TICK))),
            Some(vec![mi_write(MI_TOKEN, &hex("82be2e84"))])
        );
    }

    #[test]
    fn fails_when_the_watch_rejects_the_login_proof() {
        let mut session = logging_in();
        let _ = session.handle(notified(MI_TOKEN, TICK));

        assert_eq!(
            error_of(session.handle(notified(MI_TOKEN, "424a0b20"))),
            Some(Error::LoginRejected)
        );
    }

    #[test]
    fn asks_for_the_run_state_once_logged_in() {
        assert_eq!(
            requests(logged_in(bound()).1),
            Some(vec![lane_write(RC4_CHANNEL, "0000000001006500")])
        );
    }

    #[test]
    fn fails_when_the_clock_is_outside_the_watch_range() {
        let before_1970 = SessionConfig {
            now: LocalDateTime {
                year: 1960,
                ..EIGHT_IN_INDIA
            },
            ..bound()
        };

        assert_eq!(
            error_of(logged_in(before_1970).1),
            Some(Error::ClockOutOfRange)
        );
    }

    #[test]
    fn pushes_the_phone_clock_after_the_device_info() {
        let mut session = logged_in(bound()).0;
        let _ = answer_call(&mut session, "6bfc9784089c8baa5feb2ed3f8196232");
        let _ = answer_call(&mut session, "6bfc97051786a28651e23fc3e00186f352");
        let _ = answer_call(&mut session, "6bfc978b089a8baa5feb2ed3f819d9e3");

        assert_eq!(
            requests(session.handle(notified(RC4_CHANNEL, READY))),
            Some(vec![
                lane_write(RC4_CHANNEL, "01006bfc97011786a48e77e23fc3e0039ca1d646"),
                lane_write(RC4_CHANNEL, "02005b254dd164beee6a7b684a513e0410248832"),
                lane_write(RC4_CHANNEL, "03000bb6369363aff8"),
            ])
        );
    }

    #[test]
    fn finishes_once_the_watch_takes_the_clock() {
        let mut session = logged_in(bound()).0;
        let _ = answer_call(&mut session, "6bfc9784089c8baa5feb2ed3f8196232");
        let _ = answer_call(&mut session, "6bfc97051786a28651e23fc3e00186f352");
        let _ = answer_call(&mut session, "6bfc978b089a8baa5feb2ed3f819d9e3");

        assert_eq!(
            answer_call(&mut session, "6bfc97011786a48651e23fc3e00186af05")
                .ok()
                .map(|progress| progress.finished),
            Some(true)
        );
    }

    #[test]
    fn answers_a_heartbeat_on_the_channel_it_came_on() {
        let mut session = logging_in();

        assert_eq!(
            requests(watch_sends(&mut session, RC4_CHANNEL, HEARTBEAT)),
            Some(vec![
                lane_write(RC4_CHANNEL, SUCCESS),
                lane_write(RC4_CHANNEL, "0000000001006500"),
            ])
        );
    }

    #[test]
    fn asks_the_user_to_confirm_a_new_bind() {
        assert_eq!(
            requests(after_status(unbound(), STATUS_UNBOUND).1),
            Some(vec![
                lane_write(OPEN_CHANNEL, SUCCESS),
                lane_write(OPEN_CHANNEL, "0000000001006500"),
            ])
        );
    }

    #[test]
    fn registers_once_the_user_confirms_on_the_watch() {
        let mut session = confirming();

        assert_eq!(
            requests(watch_sends(&mut session, OPEN_CHANNEL, BIND_CONFIRMED)),
            Some(vec![
                lane_write(OPEN_CHANNEL, SUCCESS),
                mi_write(MI_EVENT, &hex("91ca85de")),
                Request::Subscribe(MI_TOKEN),
                mi_write(MI_TOKEN, &hex("4e6546580db2c41cc7ab596f")),
            ])
        );
    }

    #[test]
    fn fails_when_the_user_cancels_the_bind() {
        let mut session = confirming();

        assert_eq!(
            error_of(watch_sends(&mut session, OPEN_CHANNEL, BIND_CANCELLED)),
            Some(Error::BindDeclined(BindAck::Cancelled))
        );
    }

    #[test]
    fn ends_the_register_then_asks_for_the_device_info() {
        assert_eq!(
            requests(registering().handle(notified(MI_TOKEN, REGISTER_ANSWER))),
            Some(vec![
                mi_write(MI_TOKEN, &hex("f056d377")),
                lane_write(RC4_CHANNEL, "0000000001006600"),
            ])
        );
    }

    #[test]
    fn fails_on_a_register_answer_that_does_not_open_to_the_token() {
        assert_eq!(
            error_of(registering().handle(notified(MI_TOKEN, "afa4b60581041ab384b53612"))),
            Some(Error::RegisterAnswerMismatch)
        );
    }

    #[test]
    fn keeps_a_stored_token_for_the_next_login() {
        assert_eq!(RyeexSession::new(bound()).bound_token(), Some(&token()));
    }

    #[test]
    fn has_no_token_to_keep_before_the_register() {
        assert_eq!(registering().bound_token(), None);
    }

    #[test]
    fn keeps_the_token_once_the_watch_accepts_the_register() {
        let mut session = registering();
        let _ = session.handle(notified(MI_TOKEN, REGISTER_ANSWER));

        assert_eq!(session.bound_token(), Some(&token()));
    }

    #[test]
    fn sends_the_bind_result_with_the_status_uid_without_waiting_for_its_answer() {
        let mut session = registering();
        let _ = session.handle(notified(MI_TOKEN, REGISTER_ANSWER));
        let _ = answer_call(&mut session, "6bfc978b089d8baa5feb2ed3f8197252");
        let _ = answer_call(&mut session, "6bfc978a089a8baa5feb2ed3f819903b");

        assert_eq!(
            requests(session.handle(notified(RC4_CHANNEL, READY))),
            Some(vec![
                lane_write(RC4_CHANNEL, "01006bfc9792089b83a05feb2ed3fa1f8ea96cd8"),
                lane_write(RC4_CHANNEL, "0200a0c4c531"),
            ])
        );
    }

    #[test]
    fn sends_the_phone_app_info_once_the_bind_result_is_delivered() {
        let mut session = registering();
        let _ = session.handle(notified(MI_TOKEN, REGISTER_ANSWER));
        let _ = answer_call(&mut session, "6bfc978b089d8baa5feb2ed3f8197252");
        let _ = answer_call(&mut session, "6bfc978a089a8baa5feb2ed3f819903b");
        let _ = session.handle(notified(RC4_CHANNEL, READY));

        assert_eq!(
            requests(session.handle(notified(RC4_CHANNEL, SUCCESS))),
            Some(vec![lane_write(RC4_CHANNEL, "0000000002006900")])
        );
    }

    #[test]
    fn ignores_a_stray_mi_value_once_logged_in() {
        let mut session = logged_in(bound()).0;

        assert_eq!(
            session.handle(notified(MI_TOKEN, LOGIN_ACK)).ok(),
            Some(Progress::default())
        );
    }
}
