use super::link::{
    COMMANDS, HEALTH_NOTIFY, NOTIFY, Replies, Reply, characteristic, write, write_long,
};
use super::sync::{EarlierDays, HealthSync};
use super::{
    BindReply, ChallengeCode, Error, LongFrame, ShortFrame, bind_request, decode_bind_reply,
    decode_encrypted_auth_reply, decode_encrypted_code, encrypted_auth_request,
    encrypted_code_request, is_bind_refusal, set_time_request, transfer_abort_status,
};
use crate::readings::Sample;
use crate::session::{Characteristic, Event, Progress, Request, SavedState, Session, SessionError};
use crate::time::{LocalDateTime, UtcOffset};

const REQUIRED_CHARACTERISTICS: [u16; 3] = [COMMANDS, NOTIFY, HEALTH_NOTIFY];
const SUBSCRIPTION_ORDER: [u16; 2] = [NOTIFY, HEALTH_NOTIFY];
const SAVED_STATE_VERSION: u8 = 1;
const SAVED_BOUND: u8 = 1;
const SAVED_BOUND_WITH_CHALLENGE: u8 = 2;

/// How the watch and this phone were bound before this connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    /// Never bound: the session binds as the vendor app does, which asks the watch to clear its stored data.
    Unbound,
    /// Bound without a challenge.
    Bound,
    /// Bound by answering the watch's 12-byte challenge, which the watch wants answered on every connect.
    BoundWithChallenge,
}

impl Pairing {
    pub fn to_saved_state(self) -> Option<SavedState> {
        let code = match self {
            Pairing::Unbound => return None,
            Pairing::Bound => SAVED_BOUND,
            Pairing::BoundWithChallenge => SAVED_BOUND_WITH_CHALLENGE,
        };
        Some(SavedState(vec![SAVED_STATE_VERSION, code]))
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        match state.0.as_slice() {
            [SAVED_STATE_VERSION, SAVED_BOUND] => Ok(Pairing::Bound),
            [SAVED_STATE_VERSION, SAVED_BOUND_WITH_CHALLENGE] => Ok(Pairing::BoundWithChallenge),
            _ => Err(Error::InvalidSavedState),
        }
    }
}

/// What the phone knows before it connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now; the watch takes it in whole hours.
    pub offset: UtcOffset,
    pub pairing: Pairing,
    pub earlier_days: EarlierDays,
}

/// One IDO V3 sync: bind or answer the challenge, set the clock, then pull the stored sleep.
pub struct IdoSession {
    config: SessionConfig,
    replies: Replies,
    step: Step,
    bound_as: Pairing,
}

enum Step {
    AwaitingServices,
    Binding,
    FetchingChallenge,
    AnsweringChallenge(Vec<u8>),
    SettingClock,
    Syncing(HealthSync),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl IdoSession {
    pub fn new(config: SessionConfig) -> Self {
        IdoSession {
            config,
            replies: Replies::default(),
            step: Step::AwaitingServices,
            bound_as: Pairing::Unbound,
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
            ) if is_notification_channel(characteristic) => self.receive(step, &value),
            (step, _) => unchanged(step),
        }
    }

    fn connect(&self, characteristics: &[Characteristic]) -> Advance {
        for uuid in REQUIRED_CHARACTERISTICS {
            require(characteristics, uuid)?;
        }
        let (step, opening) = self.opening();
        let requests = SUBSCRIPTION_ORDER
            .map(|uuid| Request::Subscribe(characteristic(uuid)))
            .into_iter()
            .chain([opening])
            .collect();
        Ok((step, requesting(requests)))
    }

    fn opening(&self) -> (Step, Request) {
        match self.config.pairing {
            Pairing::Unbound => (Step::Binding, write(bind_request())),
            Pairing::BoundWithChallenge => {
                (Step::FetchingChallenge, write(encrypted_code_request()))
            }
            Pairing::Bound => self.set_clock(),
        }
    }

    fn set_clock(&self) -> (Step, Request) {
        (Step::SettingClock, write(self.set_time()))
    }

    fn set_time(&self) -> Vec<u8> {
        set_time_request(self.config.now, self.config.offset)
    }

    fn receive(&mut self, step: Step, notification: &[u8]) -> Advance {
        match self.replies.push(notification) {
            Some(Reply::Short(frame)) => self.take_short(step, &frame),
            Some(Reply::Long(frame)) => take_long(step, &frame),
            None => unchanged(step),
        }
    }

    fn take_short(&mut self, step: Step, frame: &ShortFrame) -> Advance {
        match step {
            Step::Binding if is_bind_refusal(frame) => Err(Error::BindRefused.into()),
            Step::Binding if frame.answers(&bind_request()) => {
                self.bound(decode_bind_reply(&frame.payload)?)
            }
            Step::FetchingChallenge if frame.answers(&encrypted_code_request()) => {
                Ok(answer(&decode_encrypted_code(&frame.payload)?))
            }
            Step::AnsweringChallenge(sent) if frame.answers(&sent) => {
                decode_encrypted_auth_reply(&frame.payload)?;
                self.bound_as = Pairing::BoundWithChallenge;
                Ok(one_request(self.set_clock()))
            }
            Step::SettingClock if frame.answers(&self.set_time()) => Ok(self.start_sync()),
            Step::Syncing(sync) => abort_or_wait(sync, frame),
            step => unchanged(step),
        }
    }

    fn start_sync(&self) -> (Step, Progress) {
        let sync = HealthSync::new(self.config.offset, self.config.earlier_days);
        syncing(sync, Vec::new())
    }

    fn bound(&mut self, reply: BindReply) -> Advance {
        match reply {
            BindReply::Bound => {
                self.bound_as = Pairing::Bound;
                Ok(one_request(self.set_clock()))
            }
            BindReply::Challenge(code) => Ok(answer(&code)),
            BindReply::CodeRequired { digits } => Err(Error::BindCodeRequired { digits }.into()),
            BindReply::Failed => Err(Error::BindFailed.into()),
            BindReply::AlreadyBound => Err(Error::AlreadyBound.into()),
        }
    }
}

impl Session for IdoSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    fn saved_state(&self) -> Option<SavedState> {
        self.bound_as.to_saved_state()
    }
}

fn take_long(step: Step, frame: &LongFrame) -> Advance {
    match step {
        Step::Syncing(mut sync) => match sync.take(frame)? {
            Some(samples) => Ok(syncing(sync, samples)),
            None => unchanged(Step::Syncing(sync)),
        },
        step => unchanged(step),
    }
}

fn syncing(sync: HealthSync, samples: Vec<Sample>) -> (Step, Progress) {
    match sync.request() {
        Some(request) => {
            let progress = Progress {
                samples,
                ..requesting(write_long(&request))
            };
            (Step::Syncing(sync), progress)
        }
        None => (
            Step::Finished,
            Progress {
                samples,
                ..finished()
            },
        ),
    }
}

/// The vendor library ends the health sync when the watch aborts the transfer.
fn abort_or_wait(sync: HealthSync, frame: &ShortFrame) -> Advance {
    match transfer_abort_status(frame) {
        Some(status) => Err(Error::HealthSyncAborted { status }.into()),
        None => unchanged(Step::Syncing(sync)),
    }
}

fn answer(code: &ChallengeCode) -> (Step, Progress) {
    let frame = encrypted_auth_request(code);
    one_request((Step::AnsweringChallenge(frame.clone()), write(frame)))
}

/// The vendor names no channel per reply, so replies are read from both 0AF7 and 0AF2.
fn is_notification_channel(notified: Characteristic) -> bool {
    SUBSCRIPTION_ORDER.map(characteristic).contains(&notified)
}

fn require(characteristics: &[Characteristic], uuid: u16) -> Result<(), Error> {
    if characteristics.contains(&characteristic(uuid)) {
        Ok(())
    } else {
        Err(Error::MissingCharacteristic { uuid })
    }
}

fn one_request((step, request): (Step, Request)) -> (Step, Progress) {
    (step, requesting(vec![request]))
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
    use crate::readings::{Measurement, SleepStage};
    use crate::session::Uuid;
    use crate::time::UnixSeconds;

    const SERVICE: Uuid = Uuid::short(0x0AF0);
    const AF6: Characteristic = ido_characteristic(0x0AF6);
    const AF7: Characteristic = ido_characteristic(0x0AF7);
    const AF2: Characteristic = ido_characteristic(0x0AF2);
    const AF4: Characteristic = ido_characteristic(0x0AF4);
    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const UNBOUND_WATCH: SessionConfig = SessionConfig {
        now: NOVEMBER_29_2026_10_AM,
        offset: UtcOffset { minutes: 330 },
        pairing: Pairing::Unbound,
        earlier_days: EarlierDays::new(1),
    };
    const SET_TIME: [u8; 16] = [
        0x03, 0x01, 0xEA, 0x07, 0x0B, 0x1D, 0x0A, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x05,
        0x00,
    ];
    const BIND_CHALLENGE: [u8; 17] = [
        0x04, 0x01, 0x00, 0x0C, 0x01, 0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9,
        0xBA, 0xCB,
    ];
    const CHALLENGE_ANSWER: [u8; 16] = [
        0x04, 0x05, 0x0C, 0x01, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB, 0x66, 0xA6, 0xAA, 0xEA, 0xEE,
        0xAE,
    ];

    const fn ido_characteristic(uuid: u16) -> Characteristic {
        Characteristic {
            service: SERVICE,
            uuid: Uuid::short(uuid),
        }
    }

    fn paired(pairing: Pairing) -> SessionConfig {
        SessionConfig {
            pairing,
            ..UNBOUND_WATCH
        }
    }

    fn write_request(value: &[u8]) -> Request {
        Request::Write {
            characteristic: AF6,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn notified(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: AF7,
            value: value.to_vec(),
        }
    }

    fn connected_session(config: SessionConfig) -> (IdoSession, Option<Progress>) {
        let mut session = IdoSession::new(config);
        let progress = session
            .handle(Event::Connected {
                characteristics: vec![AF6, AF7, AF2],
            })
            .ok();
        (session, progress)
    }

    fn requests_after(config: SessionConfig, replies: &[&[u8]]) -> Option<Vec<Request>> {
        let (mut session, _) = connected_session(config);
        let mut last = None;
        for reply in replies {
            last = session.handle(notified(reply)).ok();
        }
        last.map(|progress| progress.requests)
    }

    fn error_after(config: SessionConfig, replies: &[&[u8]]) -> Option<Error> {
        let (mut session, _) = connected_session(config);
        replies
            .iter()
            .find_map(|reply| session.handle(notified(reply)).err())
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_watch_without_the_0af2_health_channel() {
        let mut session = IdoSession::new(UNBOUND_WATCH);
        let result = session.handle(Event::Connected {
            characteristics: vec![AF6, AF7],
        });

        assert_eq!(
            result
                .err()
                .and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::MissingCharacteristic { uuid: 0x0AF2 })
        );
    }

    #[test]
    fn subscribes_to_0af7_then_0af2_and_binds_an_unbound_watch() {
        let (_, progress) = connected_session(UNBOUND_WATCH);

        assert_eq!(
            progress.map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(AF7),
                Request::Subscribe(AF2),
                write_request(&[0x04, 0x01, 0xF1, 0x01, 0x01, 0x02, 0x02, 0x01]),
            ])
        );
    }

    #[test]
    fn asks_a_watch_bound_with_a_challenge_for_its_code() {
        let (_, progress) = connected_session(paired(Pairing::BoundWithChallenge));

        assert_eq!(
            progress.map(|progress| progress.requests[2].clone()),
            Some(write_request(&[0x04, 0x06]))
        );
    }

    #[test]
    fn sets_the_clock_on_connect_when_bound_without_a_challenge() {
        let (_, progress) = connected_session(paired(Pairing::Bound));

        assert_eq!(
            progress.map(|progress| progress.requests[2].clone()),
            Some(write_request(&SET_TIME))
        );
    }

    #[test]
    fn answers_the_challenge_of_an_encrypted_bind() {
        assert_eq!(
            requests_after(UNBOUND_WATCH, &[&BIND_CHALLENGE]),
            Some(vec![write_request(&CHALLENGE_ANSWER)])
        );
    }

    #[test]
    fn answers_the_challenge_a_bound_watch_sends_again() {
        let code_reply = [&[0x04, 0x06, 0x0C][..], &BIND_CHALLENGE[4..]].concat();

        assert_eq!(
            requests_after(paired(Pairing::BoundWithChallenge), &[&code_reply]),
            Some(vec![write_request(&CHALLENGE_ANSWER)])
        );
    }

    #[test]
    fn sets_the_clock_once_the_watch_accepts_the_answer() {
        assert_eq!(
            requests_after(UNBOUND_WATCH, &[&BIND_CHALLENGE, &[0x04, 0x05, 0x00, 0x01]]),
            Some(vec![write_request(&SET_TIME)])
        );
    }

    #[test]
    fn sets_the_clock_after_a_bind_without_authentication() {
        assert_eq!(
            requests_after(UNBOUND_WATCH, &[&[0x04, 0x01, 0x00, 0x00]]),
            Some(vec![write_request(&SET_TIME)])
        );
    }

    #[test]
    fn fails_when_the_bind_wants_a_code_typed_in() {
        assert_eq!(
            error_after(UNBOUND_WATCH, &[&[0x04, 0x01, 0x00, 0x04]]),
            Some(Error::BindCodeRequired { digits: 4 })
        );
    }

    #[test]
    fn fails_when_the_watch_fails_the_bind() {
        assert_eq!(
            error_after(UNBOUND_WATCH, &[&[0x04, 0x01, 0x01]]),
            Some(Error::BindFailed)
        );
    }

    #[test]
    fn saves_a_plain_bind_once_the_watch_accepts_it() {
        let (mut session, _) = connected_session(UNBOUND_WATCH);
        let _ = session.handle(notified(&[0x04, 0x01, 0x00, 0x00]));

        assert_eq!(session.saved_state(), Some(SavedState(vec![0x01, 0x01])));
    }

    #[test]
    fn keeps_no_state_before_an_unbound_watch_answers() {
        let (session, _) = connected_session(UNBOUND_WATCH);

        assert_eq!(session.saved_state(), None);
    }

    #[test]
    fn reads_back_a_saved_challenge_pairing() {
        let saved = Pairing::BoundWithChallenge.to_saved_state();

        assert_eq!(
            saved.map(|state| Pairing::from_saved_state(&state)),
            Some(Ok(Pairing::BoundWithChallenge))
        );
    }

    #[test]
    fn rejects_a_saved_pairing_it_does_not_know() {
        assert_eq!(
            Pairing::from_saved_state(&SavedState(vec![0x01, 0x09])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn fails_when_the_watch_is_already_bound() {
        assert_eq!(
            error_after(UNBOUND_WATCH, &[&[0x04, 0x01, 0x02]]),
            Some(Error::AlreadyBound)
        );
    }

    #[test]
    fn fails_when_the_user_refuses_the_bind_on_the_watch() {
        assert_eq!(
            error_after(UNBOUND_WATCH, &[&[0x04, 0x04]]),
            Some(Error::BindRefused)
        );
    }

    #[test]
    fn fails_when_the_watch_rejects_the_answer() {
        assert_eq!(
            error_after(UNBOUND_WATCH, &[&BIND_CHALLENGE, &[0x04, 0x05, 0x01]]),
            Some(Error::AuthRejected { code: 1 })
        );
    }

    #[test]
    fn ignores_a_frame_the_bind_does_not_wait_for() {
        assert_eq!(
            requests_after(UNBOUND_WATCH, &[&[0x03, 0x01]]),
            Some(Vec::new())
        );
    }

    #[test]
    fn ignores_a_bind_reply_on_a_channel_it_did_not_subscribe() {
        let (mut session, _) = connected_session(UNBOUND_WATCH);
        let progress = session.handle(Event::Notified {
            characteristic: AF4,
            value: vec![0x04, 0x01, 0x00, 0x00],
        });

        assert_eq!(progress.ok(), Some(Progress::default()));
    }

    #[test]
    fn fails_when_the_watch_aborts_the_health_transfer() {
        assert_eq!(
            error_after(
                paired(Pairing::Bound),
                &[&[0x03, 0x01], &[0x34, 0x02, 0x00]]
            ),
            Some(Error::HealthSyncAborted { status: 0 })
        );
    }

    const AF1: Characteristic = ido_characteristic(0x0AF1);
    const HEALTH_SIZE_REQUEST: [u8; 14] = [
        0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x0B, 0x00, 0x05, 0x00, 0x02, 0x00, 0x16, 0x36,
    ];
    const TODAY_SLEEP_START: [u8; 19] = [
        0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x04, 0x00, 0x03, 0x00, 0x00, 0x07, 0x01,
        0x00, 0x00, 0x43, 0x47,
    ];
    const TODAY_SLEEP_STOP: [u8; 19] = [
        0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x04, 0x00, 0x04, 0x00, 0x01, 0x07, 0x01,
        0x00, 0x00, 0x56, 0xF4,
    ];
    const EARLIER_SLEEP_START: [u8; 19] = [
        0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x04, 0x00, 0x05, 0x00, 0x00, 0x07, 0x00,
        0x00, 0x00, 0x56, 0xD1,
    ];

    fn conversation_events() -> Vec<(&'static str, Event)> {
        let reply = |label, value: &[u8]| (label, notified(value));
        let health = |label, value: &[u8]| {
            let event = Event::Notified {
                characteristic: AF2,
                value: value.to_vec(),
            };
            (label, event)
        };
        let written = ("written", Event::Written(AF6));
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![AF1, AF2, AF4, AF6, AF7],
                },
            ),
            ("subscribed", Event::Subscribed(AF7)),
            ("subscribed", Event::Subscribed(AF2)),
            written.clone(),
            reply("bind challenge", &BIND_CHALLENGE),
            written.clone(),
            reply("answer accepted", &[0x04, 0x05, 0x00, 0x01]),
            written.clone(),
            reply("clock acknowledged", &[0x03, 0x01]),
            written.clone(),
            health(
                "size",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x05, 0x00, 0x02, 0x00, 0x00,
                    0x10, 0x00, 0x00, 0x00, 0xBB, 0x69,
                ],
            ),
            written.clone(),
            health(
                "last night 1",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x47, 0x00, 0x04, 0x00, 0x03, 0x00, 0x00,
                    0x07, 0x01, 0x00, 0x00, 0x03, 0x00, 0x28,
                ],
            ),
            health(
                "last night 2",
                &[
                    0x33, 0x00, 0x2E, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0xEA, 0x07, 0x0B, 0x1C,
                    0x17, 0x1E, 0xEA, 0x07, 0x0B, 0x1D, 0x00,
                ],
            ),
            reply("live data", &[0x02, 0xA0, 0x10, 0x27]),
            health(
                "last night 3",
                &[
                    0x33, 0x32, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00,
                ],
            ),
            health(
                "last night 4",
                &[
                    0x33, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x1E, 0x03, 0x2D,
                    0x01, 0x05, 0x5D, 0x80,
                ],
            ),
            written.clone(),
            health(
                "more days 1",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x19, 0x00, 0x04, 0x00, 0x04, 0x00, 0x01,
                    0x07, 0x01, 0x00, 0x00, 0x00, 0x00, 0x28,
                ],
            ),
            health(
                "more days 2",
                &[0x33, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x59, 0xA6],
            ),
            written.clone(),
            health(
                "earlier night 1",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x45, 0x00, 0x04, 0x00, 0x05, 0x00, 0x00,
                    0x07, 0x00, 0x00, 0x00, 0x02, 0x00, 0x28,
                ],
            ),
            health(
                "earlier night 2",
                &[
                    0x33, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0xEA, 0x07, 0x0B, 0x1B,
                    0x16, 0x00, 0xEA, 0x07, 0x0B, 0x1B, 0x17,
                ],
            ),
            health(
                "earlier night 3",
                &[
                    0x33, 0x14, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00,
                ],
            ),
            health(
                "earlier night 4",
                &[
                    0x33, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x3C, 0x02, 0x14,
                    0x51, 0x88,
                ],
            ),
            written.clone(),
            health(
                "no more days 1",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x19, 0x00, 0x04, 0x00, 0x06, 0x00, 0x01,
                    0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x28,
                ],
            ),
            health(
                "no more days 2",
                &[0x33, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x64, 0xF5],
            ),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = IdoSession::new(UNBOUND_WATCH);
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

    fn sleep(start: u32, end: u32, stage: SleepStage) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        }
    }

    #[test]
    fn conversation_asks_for_the_pending_size_once_the_clock_is_set() {
        assert_eq!(
            progress_after("clock acknowledged").map(|progress| progress.requests),
            Some(vec![write_request(&HEALTH_SIZE_REQUEST)])
        );
    }

    #[test]
    fn conversation_asks_for_the_sleep_of_today_after_the_size() {
        assert_eq!(
            progress_after("size").map(|progress| progress.requests),
            Some(vec![write_request(&TODAY_SLEEP_START)])
        );
    }

    #[test]
    fn conversation_stops_today_once_the_whole_night_arrived() {
        assert_eq!(
            progress_after("last night 4").map(|progress| progress.requests),
            Some(vec![write_request(&TODAY_SLEEP_STOP)])
        );
    }

    #[test]
    fn conversation_asks_for_the_earlier_day_the_watch_has_pending() {
        assert_eq!(
            progress_after("more days 2").map(|progress| progress.requests),
            Some(vec![write_request(&EARLIER_SLEEP_START)])
        );
    }

    #[test]
    fn conversation_ignores_frames_no_step_waits_for() {
        let ignored = ["live data", "last night 1", "more days 1", "written"];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_finishes_once_no_more_days_are_pending() {
        assert_eq!(
            progress_after("no more days 2").map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn conversation_turns_both_nights_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });

        assert_eq!(
            samples,
            Ok(vec![
                sleep(1_795_888_800, 1_795_890_600, SleepStage::Light),
                sleep(1_795_890_600, 1_795_893_300, SleepStage::Deep),
                sleep(1_795_893_300, 1_795_893_600, SleepStage::Awake),
                sleep(1_795_797_000, 1_795_800_600, SleepStage::Deep),
                sleep(1_795_800_600, 1_795_801_800, SleepStage::Light),
            ])
        );
    }
}
