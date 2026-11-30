use std::collections::VecDeque;

use super::calls::{MessageSessions, PendingReply, answer_to};
use super::link::{Link, OPEN_CHANNEL, RC4_CHANNEL, Received, VOICE_STREAM};
use super::state::to_saved_state;
use super::sync::HealthSync;
use super::{
    BindAck, Channel, Cmd, DeviceStatus, Error, LoginKey, MacAddress, Message, MessageKind,
    Request as Command, TimeParam, Token, bind_ack_start, bind_succeeded, check_register_answer,
    decode_bind_ack_result, decode_device_status, decode_heartbeat, get_device_credential,
    get_device_info, get_device_run_state, get_device_status, login_session_start,
    register_session_end, register_session_start, register_token, set_phone_app_info,
    set_time_param,
};
use crate::readings::{Measurement, Sample};
use crate::session::{
    Characteristic, Clock, Event, LiveMeasurement, LiveSettings, Progress, Request, SavedState,
    Session, SessionError, UnsupportedMeasurement, Uuid,
};
use crate::time::{LocalDateTime, UtcOffset};

const MI_SERVICE: u16 = 0xFE95;
const MI_TOKEN: Characteristic = mi_characteristic(0x0001);
const MI_EVENT: Characteristic = mi_characteristic(0x0010);
const REQUIRED_CHARACTERISTICS: [Characteristic; 4] =
    [OPEN_CHANNEL, RC4_CHANNEL, MI_TOKEN, MI_EVENT];
const SUBSCRIPTION_ORDER: [Characteristic; 3] = [OPEN_CHANNEL, RC4_CHANNEL, VOICE_STREAM];
const REQUESTED_MTU: u16 = 247;
const SECONDS_PER_MINUTE: i32 = 60;
/// No watch reports a rate of 0 as a reading, and the facts give no range for the heartbeat's rate.
const NO_HEART_RATE: u32 = 0;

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

/// One Ryeex Wear sync: read the status, log in with the stored token or bind, set the clock, then pull health,
/// or answer the watch's heartbeats and stream their latest heart rate until stopped.
pub struct RyeexSession {
    config: SessionConfig,
    purpose: Purpose,
    link: Link,
    sessions: MessageSessions,
    pending: Option<PendingReply>,
    bound_token: Option<Token>,
    step: Step,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(Clock),
}

enum Step {
    AwaitingServices,
    ReadingStatus,
    ConfirmingBind(Binding),
    Registering(Binding),
    LoggingIn,
    ProvingLogin(LoginKey),
    Calling(VecDeque<Call>),
    Syncing(HealthSync),
    Streaming(Clock),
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
            purpose: Purpose::History,
            sessions: MessageSessions::new(),
            pending: None,
            step: Step::AwaitingServices,
        }
    }

    /// Streams the latest heart rate of the watch's heartbeats; the facts name no command that starts them.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        match live.measurement {
            LiveMeasurement::HeartRate => Ok(RyeexSession {
                purpose: Purpose::Live(live.clock),
                ..Self::new(config)
            }),
            unsupported => Err(UnsupportedMeasurement(unsupported)),
        }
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
            (Step::Streaming(clock), Cmd::CMD_HEARTBEAT_DATA) => {
                let samples = heartbeat_samples(clock, &request.value)?;
                let (step, answered) =
                    self.answer_watch_request(Step::Streaming(clock), channel, request)?;
                Ok((
                    step,
                    Progress {
                        samples,
                        ..answered
                    },
                ))
            }
            (step, _) => self.answer_watch_request(step, channel, request),
        }
    }

    fn answer_watch_request(&mut self, step: Step, channel: Channel, request: &Message) -> Advance {
        let answer = answer_to(channel, request)
            .map(|response| self.link.answer(channel, &response))
            .transpose()?;
        Ok((step, requesting(answer.unwrap_or_default())))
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
            Step::Syncing(sync) => self.take_history(sync, value),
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
            None => match self.purpose {
                Purpose::History => self.sync_next(HealthSync::new(self.config.offset), Vec::new()),
                Purpose::Live(clock) => Ok((Step::Streaming(clock), Progress::default())),
            },
        }
    }

    fn take_history(&mut self, mut sync: HealthSync, value: &[u8]) -> Advance {
        let samples = sync.take(value)?;
        self.sync_next(sync, samples)
    }

    fn sync_next(&mut self, sync: HealthSync, samples: Vec<Sample>) -> Advance {
        let progress = Progress {
            samples,
            ..Progress::default()
        };
        match sync.query() {
            Some(query) => {
                let requests = self.call(&query)?;
                Ok((
                    Step::Syncing(sync),
                    Progress {
                        requests,
                        ..progress
                    },
                ))
            }
            None => Ok((
                Step::Finished,
                Progress {
                    finished: true,
                    ..progress
                },
            )),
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

    fn saved_state(&self) -> Option<SavedState> {
        self.bound_token.as_ref().map(to_saved_state)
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

/// The heartbeat's latest rate, dated when it is heard; the push carries no time.
fn heartbeat_samples(clock: Clock, value: &[u8]) -> Result<Vec<Sample>, Error> {
    let latest = decode_heartbeat(value)?.latest_heart_rate_bpm;
    let now = clock();
    Ok(u8::try_from(latest)
        .ok()
        .filter(|_| latest != NO_HEART_RATE)
        .map(|bpm| Sample {
            start: now,
            end: now,
            measurement: Measurement::HeartRate { bpm },
        })
        .into_iter()
        .collect())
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
    use crate::readings::Measurement;
    use crate::ryeex::{MessageSession, PartLength, success_response};
    use crate::time::UnixSeconds;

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
    fn sent_by_watch(label: &str, characteristic: Characteristic, payload: &str) -> Script {
        let payload = hex(payload);
        let chunks: Vec<&[u8]> = payload.chunks(WATCH_CHUNK_LENGTH).collect();
        let total = u16::try_from(chunks.len()).unwrap_or_default();
        let part = format!("{label} part");
        let command_packet = Event::Notified {
            characteristic,
            value: [&[0, 0, 0, 0][..], &total.to_le_bytes()].concat(),
        };
        let mut script = vec![line(&part, command_packet)];
        script.extend((1..=total).zip(chunks).map(|(number, chunk)| {
            let data_packet = Event::Notified {
                characteristic,
                value: [&number.to_le_bytes()[..], chunk].concat(),
            };
            let is_last = number == total;
            line(if is_last { label } else { &part }, data_packet)
        }));
        script
    }

    fn watch_sends(
        session: &mut RyeexSession,
        characteristic: Characteristic,
        payload: &str,
    ) -> Result<Progress, SessionError> {
        let mut progress = Progress::default();
        for (_, event) in sent_by_watch("", characteristic, payload) {
            progress = session.handle(event)?;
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
    fn asks_for_the_brief_once_the_watch_takes_the_clock() {
        let mut session = logged_in(bound()).0;
        let _ = answer_call(&mut session, RUN_STATE_REPLY);
        let _ = answer_call(&mut session, PHONE_APP_INFO_REPLY);
        let _ = answer_call(&mut session, DEVICE_INFO_REPLY);

        assert_eq!(
            requests(answer_call(&mut session, CLOCK_REPLY)),
            Some(vec![
                lane_write(RC4_CHANNEL, SUCCESS),
                lane_write(RC4_CHANNEL, "0000000001006900"),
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
        assert_eq!(
            RyeexSession::new(bound()).saved_state(),
            Some(to_saved_state(&token()))
        );
    }

    #[test]
    fn has_no_token_to_keep_before_the_register() {
        assert_eq!(registering().saved_state(), None);
    }

    #[test]
    fn keeps_the_token_once_the_watch_accepts_the_register() {
        let mut session = registering();
        let _ = session.handle(notified(MI_TOKEN, REGISTER_ANSWER));

        assert_eq!(session.saved_state(), Some(to_saved_state(&token())));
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

    const RUN_STATE_REPLY: &str = "6bfc9784089c8baa5feb2ed3f8196232";
    const PHONE_APP_INFO_REPLY: &str = "6bfc97051786a28651e23fc3e00186f352";
    const DEVICE_INFO_REPLY: &str = "6bfc978b089a8baa5feb2ed3f819d9e3";
    const CLOCK_QUERY: &str = concat!(
        "6bfc97011786a48e77e23fc3e0039ca1d6465b254dd164beee6a7b684a513e04102488320bb636",
        "9363aff8"
    );
    const CLOCK_REPLY: &str = "6bfc97011786a48651e23fc3e00186af05";
    const BRIEF_REPLY: &str = "6bfc975c1786a78647e23fc3e001868b76d0f7957ad3be57deece3";
    const HEARTBEAT_ANSWER: &str = "6bfc97351886338d7dec36d2f0199ea9165b";
    const HEALTH_QUERY: &str = "6bfc97431786a68e5de23fc3e00382a37cb2c42cbc";
    const HEALTH_REPLY: &str = concat!(
        "6bfc97431786a686d6e836d2f0199ea95c22f4f76dd3982ee3330823273f06021d60a22906c75fd532",
        "cd7f392e2a16fda64208602f659f5604e937daff52f97e4801c1d8415b9944cf031b474182fde1a7b5",
        "8493af6ca2ff3c1c5152038f6992d3d7e40b138f5139285f0363c88c471c8504fd5de6ad8a110f9086",
        "0473932ad6d741d7c749dfe389c7b994b15036f4deba99786e39ca40eeb98d8094184a0a755e42eeb0",
        "6dd0118ccc8b88aaa69ad7e5bff2e8a397911ccf6e3d632c40dc9ca9205ca1330ef5eae3d1a92862c9",
        "3d994a40a45f54d10f99679c8c2e7b089d41a4c9f8a49da7822770b807f328ce8c31c64cba2da418c1",
        "803393ed4f729694dcd9017e31fbe916fcee4cdb19a729"
    );
    const FINALIZE_QUERY: &str = "6bfc974f1886a98e59e23fc3e0038ea378d0f7957ad1bddd95";
    const FINALIZE_REPLY: &str = "6bfc974f1886a98651e23fc3e00186791d";
    const MIDNIGHT_IN_INDIA: u32 = 1_795_890_600;

    type Script = Vec<(String, Event)>;

    fn line(label: &str, event: Event) -> (String, Event) {
        (label.to_string(), event)
    }

    /// The watch acks the app's transfer ready, then done.
    fn acked_by_watch(label: &str, characteristic: Characteristic) -> Script {
        vec![
            line(&format!("{label} ready"), notified(characteristic, READY)),
            line(
                &format!("{label} delivered"),
                notified(characteristic, SUCCESS),
            ),
        ]
    }

    fn call(label: &str, reply: &str) -> Script {
        [
            acked_by_watch(label, RC4_CHANNEL),
            sent_by_watch(label, RC4_CHANNEL, reply),
        ]
        .concat()
    }

    fn conversation_script() -> Script {
        let mi = |label: &str, value: &str| line(label, notified(MI_TOKEN, value));
        [
            vec![
                line(
                    "connected",
                    Event::Connected {
                        characteristics: vec![
                            OPEN_CHANNEL,
                            RC4_CHANNEL,
                            VOICE_STREAM,
                            MI_TOKEN,
                            MI_EVENT,
                        ],
                    },
                ),
                line("mtu", Event::MtuChanged { mtu: 247 }),
                line("subscribed", Event::Subscribed(OPEN_CHANNEL)),
            ],
            acked_by_watch("status", OPEN_CHANNEL),
            sent_by_watch("status", OPEN_CHANNEL, STATUS_BOUND),
            vec![
                mi("tick", TICK),
                mi("login ack", LOGIN_ACK),
                line("voice", notified(VOICE_STREAM, "aaeabdac")),
                mi("stray mi value", LOGIN_ACK),
            ],
            call("run state", RUN_STATE_REPLY),
            call("phone app info", PHONE_APP_INFO_REPLY),
            acked_by_watch("device info", RC4_CHANNEL),
            sent_by_watch("stale run state", RC4_CHANNEL, RUN_STATE_REPLY),
            sent_by_watch("device info", RC4_CHANNEL, DEVICE_INFO_REPLY),
            call("clock", CLOCK_REPLY),
            acked_by_watch("brief", RC4_CHANNEL),
            sent_by_watch("heartbeat", RC4_CHANNEL, HEARTBEAT),
            acked_by_watch("heartbeat answer", RC4_CHANNEL),
            sent_by_watch("brief", RC4_CHANNEL, BRIEF_REPLY),
            call("health", HEALTH_REPLY),
            call("finalize", FINALIZE_REPLY),
        ]
        .concat()
    }

    /// Plays the whole conversation; an error ends it and names the line that caused it.
    fn converse() -> Result<Vec<(String, Progress)>, String> {
        let mut session = RyeexSession::new(bound());
        conversation_script()
            .into_iter()
            .map(|(label, event)| {
                session
                    .handle(event)
                    .map(|progress| (label.clone(), progress))
                    .map_err(|error| format!("{label}: {error}"))
            })
            .collect()
    }

    fn progress_after(label: &str) -> Option<Progress> {
        converse()
            .ok()?
            .into_iter()
            .find(|(line, _)| line == label)
            .map(|(_, progress)| progress)
    }

    fn requests_after(label: &str) -> Option<Vec<Request>> {
        progress_after(label).map(|progress| progress.requests)
    }

    fn single_packet(characteristic: Characteristic, payload: &str) -> Option<Vec<Request>> {
        Some(vec![lane_write(characteristic, &format!("0100{payload}"))])
    }

    fn sample(start: u32, length: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + length),
            measurement,
        }
    }

    #[test]
    fn conversation_opens_with_the_mtu_every_subscription_and_the_status_query() {
        assert_eq!(
            requests_after("connected"),
            Some(vec![
                Request::RequestMtu { mtu: 247 },
                Request::Subscribe(OPEN_CHANNEL),
                Request::Subscribe(RC4_CHANNEL),
                Request::Subscribe(VOICE_STREAM),
                lane_write(OPEN_CHANNEL, "0000000001006400"),
            ])
        );
    }

    #[test]
    fn conversation_writes_the_clock_in_one_packet_once_the_status_gives_the_mtu() {
        assert_eq!(
            requests_after("clock ready"),
            single_packet(RC4_CHANNEL, CLOCK_QUERY)
        );
    }

    #[test]
    fn conversation_answers_the_heartbeat_with_code_0() {
        assert_eq!(
            requests_after("heartbeat answer ready"),
            single_packet(RC4_CHANNEL, HEARTBEAT_ANSWER)
        );
    }

    #[test]
    fn conversation_asks_for_the_health_file_the_brief_lists() {
        assert_eq!(
            requests_after("health ready"),
            single_packet(RC4_CHANNEL, HEALTH_QUERY)
        );
    }

    #[test]
    fn conversation_deletes_the_file_it_read() {
        assert_eq!(
            requests_after("finalize ready"),
            single_packet(RC4_CHANNEL, FINALIZE_QUERY)
        );
    }

    #[test]
    fn conversation_finishes_once_the_watch_takes_the_finalize() {
        assert_eq!(
            progress_after("finalize").map(|progress| (progress.requests, progress.finished)),
            Some((vec![lane_write(RC4_CHANNEL, SUCCESS)], true))
        );
    }

    #[test]
    fn conversation_ignores_what_no_step_waits_for() {
        let ignored = ["subscribed", "voice", "stray mi value", "stale run state"];

        assert_eq!(
            ignored.map(requests_after),
            [
                Some(Vec::new()),
                Some(Vec::new()),
                Some(Vec::new()),
                Some(vec![lane_write(RC4_CHANNEL, SUCCESS)]),
            ]
        );
    }

    #[test]
    fn conversation_turns_the_health_file_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });

        assert_eq!(
            samples,
            Ok(vec![
                sample(MIDNIGHT_IN_INDIA, 300, Measurement::StepCount(0)),
                sample(MIDNIGHT_IN_INDIA + 300, 300, Measurement::StepCount(100)),
                sample(MIDNIGHT_IN_INDIA + 600, 300, Measurement::StepCount(50)),
                sample(MIDNIGHT_IN_INDIA, 300, Measurement::Distance { meters: 0 }),
                sample(
                    MIDNIGHT_IN_INDIA + 300,
                    300,
                    Measurement::Distance { meters: 250 }
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 600,
                    300,
                    Measurement::Distance { meters: 40 }
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 300,
                    300,
                    Measurement::EnergyBurned { joules: 4184 }
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 600,
                    300,
                    Measurement::EnergyBurned { joules: 8996 }
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 28_800,
                    300,
                    Measurement::HeartRate { bpm: 72 }
                ),
                sample(
                    MIDNIGHT_IN_INDIA,
                    86_400,
                    Measurement::RestingHeartRate { bpm: 58 }
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 28_800,
                    300,
                    Measurement::Stress { score: 40 }
                ),
                sample(
                    MIDNIGHT_IN_INDIA + 29_400,
                    300,
                    Measurement::Stress { score: 100 }
                ),
            ])
        );
    }

    const LIVE_CLOCK_NOW: UnixSeconds = UnixSeconds(1_796_000_000);
    const HEARTBEAT_SESSION: u32 = 0x0102;
    const HEARTBEAT_AT_72: &str = "0a05312e302e35105518f02e20002848";
    const HEARTBEAT_AT_0: &str = "0a05312e302e35105518f02e20002800";
    const HEARTBEAT_AT_256: &str = "0a05312e302e35105518f02e2000288002";

    fn live_clock() -> UnixSeconds {
        LIVE_CLOCK_NOW
    }

    fn live_settings(measurement: LiveMeasurement) -> LiveSettings {
        LiveSettings {
            measurement,
            clock: live_clock,
        }
    }

    fn live_session() -> RyeexSession {
        RyeexSession::live(bound(), live_settings(LiveMeasurement::HeartRate))
            .expect("heart rate streams")
    }

    /// Plays the conversation of a live session up to the line that ends its last call, the clock.
    fn streaming_session() -> RyeexSession {
        let mut session = live_session();
        for (label, event) in conversation_script() {
            let _ = session.handle(event);
            if label == "clock" {
                break;
            }
        }
        session
    }

    fn live_heart_rate_now(bpm: u8) -> Sample {
        Sample {
            start: LIVE_CLOCK_NOW,
            end: LIVE_CLOCK_NOW,
            measurement: Measurement::HeartRate { bpm },
        }
    }

    /// The watch's CMD_HEARTBEAT_DATA push carrying `value`, sealed on the RC4 channel.
    fn heartbeat_push(value: &str) -> String {
        let push = Command {
            cmd: Cmd::CMD_HEARTBEAT_DATA,
            channel: Channel::Rc4,
            body: hex(value),
        };
        let parts = push.parts(
            MessageSession(HEARTBEAT_SESSION),
            PartLength::BEFORE_DEVICE_STATUS,
        );
        hex_text(&token().seal(&parts[0]))
    }

    fn hex_text(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn dates_the_latest_heart_rate_of_a_heartbeat_by_the_clock() {
        let mut session = streaming_session();

        assert_eq!(
            watch_sends(&mut session, RC4_CHANNEL, &heartbeat_push(HEARTBEAT_AT_72))
                .ok()
                .map(|progress| progress.samples),
            Some(vec![live_heart_rate_now(72)])
        );
    }

    #[test]
    fn answers_a_live_heartbeat_with_code_0_in_its_own_session() {
        let mut session = streaming_session();
        let _ = watch_sends(&mut session, RC4_CHANNEL, &heartbeat_push(HEARTBEAT_AT_72));
        let answer = token().seal(&success_response(
            Cmd::CMD_HEARTBEAT_DATA,
            MessageSession(HEARTBEAT_SESSION),
        ));

        assert_eq!(
            requests(session.handle(notified(RC4_CHANNEL, READY))),
            single_packet(RC4_CHANNEL, &hex_text(&answer))
        );
    }

    #[test]
    fn reads_no_health_file_once_the_live_clock_is_set() {
        let mut session = live_session();
        let mut after_clock = Progress::default();
        for (label, event) in conversation_script() {
            let progress = session.handle(event).unwrap_or_default();
            if label == "clock" {
                after_clock = progress;
                break;
            }
        }

        assert_eq!(after_clock.requests, vec![lane_write(RC4_CHANNEL, SUCCESS)]);
    }

    #[test]
    fn hears_no_heartbeat_before_the_clock_is_set() {
        let mut session = live_session();
        let _ = session.handle(Event::Connected {
            characteristics: vec![OPEN_CHANNEL, RC4_CHANNEL, MI_TOKEN, MI_EVENT],
        });

        assert_eq!(
            watch_sends(&mut session, RC4_CHANNEL, &heartbeat_push(HEARTBEAT_AT_72))
                .ok()
                .map(|progress| progress.samples),
            Some(Vec::new())
        );
    }

    #[test]
    fn dates_a_heartbeat_rate_at_the_instant_it_is_heard() {
        assert_eq!(
            heartbeat_samples(live_clock, &hex(HEARTBEAT_AT_72)),
            Ok(vec![live_heart_rate_now(72)])
        );
    }

    #[test]
    fn skips_a_heartbeat_rate_of_zero() {
        assert_eq!(
            heartbeat_samples(live_clock, &hex(HEARTBEAT_AT_0)),
            Ok(Vec::new())
        );
    }

    #[test]
    fn skips_a_heartbeat_rate_no_reading_can_hold() {
        assert_eq!(
            heartbeat_samples(live_clock, &hex(HEARTBEAT_AT_256)),
            Ok(Vec::new())
        );
    }

    #[test]
    fn refuses_a_live_measurement_the_facts_do_not_stream() {
        assert_eq!(
            RyeexSession::live(bound(), live_settings(LiveMeasurement::Stress)).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }
}
