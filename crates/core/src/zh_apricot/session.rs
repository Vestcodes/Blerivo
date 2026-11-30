use super::Error;
use super::bind::{
    WatchToken, bind_check_command, bind_result_command, decode_bind_check, decode_verify_result,
    verify_user_number_command,
};
use super::history::{decode_fitness_id_list, fitness_id_list_command};
use super::link::{COMMANDS, Link, REPLIES, Received, apricot_characteristic};
use super::live::LiveStream;
use super::sewear::{
    decode_binding_status, decode_packet_size, inquiry_binding_status_command, mtu_request_command,
    set_time_command,
};
use super::sync::{Fetched, HistorySync};
use crate::session::{
    Characteristic, Event, LiveSettings, Progress, Request, SavedState, Session, SessionError,
    UnsupportedMeasurement, Uuid,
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

/// What the phone knows before it connects; the watch lists every record it keeps, so there is no history depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, sent with the clock in quarter hours.
    pub offset: UtcOffset,
    pub pairing: Pairing,
}

/// One ZH Apricot history sync: agree the packet size, verify the token or bind, set the clock, then fetch and
/// confirm each record of a kind with documented units: steps, sleep, heart rate, SpO2, stress and temperature, and
/// each stored ECG in raw units. A live session sets the clock, then streams one measurement instead.
pub struct ZhApricotSession {
    config: SessionConfig,
    live: Option<LiveStream>,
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
    Listing,
    Fetching(HistorySync),
    Confirming,
    Streaming(LiveStream),
    /// Waits until the watch is done with the stop.
    Closing,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl ZhApricotSession {
    pub fn new(config: SessionConfig) -> Self {
        ZhApricotSession {
            config,
            live: None,
            link: Link::new(),
            step: Step::AwaitingServices,
            bound_token: None,
        }
    }

    /// Streams heart rate, today's steps or the ECG until stopped.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let stream = LiveStream::new(live, config.offset)?;
        Ok(ZhApricotSession {
            live: Some(stream),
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
                self.set_clock_then_start()
            }
            Step::Confirming | Step::Closing => Ok((Step::Finished, finished())),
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
            Step::Listing => self.listed(sewear),
            Step::Fetching(sync) => self.fetched(sync, sewear),
            Step::Streaming(stream) => self.streamed(stream, sewear),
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
            self.set_clock_then_start()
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

    /// The list or the live measurement goes out once the watch is done with the clock.
    fn set_clock_then_start(&mut self) -> Advance {
        let now = self
            .config
            .now
            .instant(self.config.offset)
            .ok_or(Error::ClockOutOfRange)?;
        let mut requests = self.link.send(&set_time_command(now, self.config.offset))?;
        let (step, start) = match self.live.take() {
            Some(stream) => {
                let start = stream.start_command();
                (Step::Streaming(stream), start)
            }
            None => (Step::Listing, fitness_id_list_command()),
        };
        requests.extend(self.link.send(&start)?);
        Ok((step, requesting(requests)))
    }

    fn listed(&mut self, sewear: &[u8]) -> Advance {
        let Some(ids) = answering(decode_fitness_id_list(sewear))? else {
            return unchanged(Step::Listing);
        };
        match HistorySync::start(ids) {
            Some(sync) => {
                let request = sync.request();
                self.send(Step::Fetching(sync), &request)
            }
            None => Ok((Step::Finished, finished())),
        }
    }

    /// The vendor confirms each record once parsed, then asks for the next; the last confirm ends the sync.
    fn fetched(&mut self, mut sync: HistorySync, sewear: &[u8]) -> Advance {
        let taken = answering(sync.take(sewear, self.config.offset))?.flatten();
        let Some(Fetched {
            samples,
            ecg_recordings,
            confirm,
        }) = taken
        else {
            return unchanged(Step::Fetching(sync));
        };
        let mut requests = self.link.send(&confirm)?;
        let step = match sync.next() {
            Some(next) => {
                requests.extend(self.link.send(&next.request())?);
                Step::Fetching(next)
            }
            None => Step::Confirming,
        };
        let progress = Progress {
            samples,
            ecg_recordings,
            ..requesting(requests)
        };
        Ok((step, progress))
    }

    /// When the watch ends a measurement, the phone ends it too.
    fn streamed(&mut self, mut stream: LiveStream, sewear: &[u8]) -> Advance {
        let taken = stream.take(sewear)?;
        let progress = Progress {
            samples: taken.samples,
            ecg_recordings: taken.ecg_recordings,
            ..Progress::default()
        };
        if !taken.is_ended {
            return Ok((Step::Streaming(stream), progress));
        }
        let requests = self.link.send(&stream.stop_command())?;
        Ok((
            Step::Closing,
            Progress {
                requests,
                ..progress
            },
        ))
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

    /// A live measurement closes once the watch is done with the stop; anything else ends at once.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Streaming(stream) = std::mem::replace(&mut self.step, Step::Finished) else {
            return Ok(finished());
        };
        let requests = self.link.send(&stream.stop_command())?;
        self.step = Step::Closing;
        Ok(requesting(requests))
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
    use crate::readings::{EcgRecording, Measurement, Sample, SleepStage};
    use crate::session::LiveMeasurement;
    use crate::time::UnixSeconds;
    use std::sync::atomic::{AtomicU32, Ordering};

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

    fn clock_set() -> Vec<Event> {
        [
            told_bound(&WATCH_BOUND),
            delivered(),
            reply(&TOKEN_HELD),
            delivered(),
        ]
        .concat()
    }

    #[test]
    fn lists_the_history_once_the_watch_is_done_with_the_clock() {
        let events = [clock_set(), vec![notified(COMMANDS, &READY)]].concat();

        assert_eq!(
            last_progress(bound(), events).map(|progress| progress.requests),
            Some(vec![command(&[0x01, 0x00, 0x08, 0x70])])
        );
    }

    #[test]
    fn finishes_when_the_watch_lists_no_record_the_sync_takes() {
        let spot_temperature_only = [
            0x08, 0x70, 0x4A, 0x0F, 0x12, 0x0D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0x09,
        ];
        let events = [clock_set(), delivered(), reply(&spot_temperature_only)].concat();

        assert_eq!(
            last_progress(bound(), events).map(|progress| progress.finished),
            Some(true)
        );
    }

    #[test]
    fn fails_when_the_watch_answers_a_record_request_with_an_error() {
        let daily_and_spot_spo2 = [
            0x08, 0x70, 0x4A, 0x1A, 0x12, 0x18, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D,
            0x10, 0x05,
        ];
        let events = [
            clock_set(),
            delivered(),
            reply(&daily_and_spot_spo2),
            delivered(),
            reply(&[0x08, 0x71, 0xA0, 0x06, 0x03]),
        ]
        .concat();

        assert_eq!(error(bound(), events), Some(Error::DeviceError { code: 3 }));
    }

    #[test]
    fn turns_a_listed_ring_respiratory_rate_record_into_samples() {
        let respiratory_rate_only = [
            0x08, 0x70, 0x4A, 0x0F, 0x12, 0x0D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1D, 0x10, 0x13,
        ];
        let record = [
            0x08, 0x71, 0x4A, 0x16, 0xBA, 0x01, 0x13, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F,
            0x10, 0x0B, 0x18, 0x1D, 0x12, 0x06, 0x03, 0x04, 0x3C, 0x3D, 0x00, 0x0E,
        ];
        let events = [
            clock_set(),
            delivered(),
            reply(&respiratory_rate_only),
            delivered(),
            reply(&record),
        ]
        .concat();

        assert_eq!(
            last_progress(bound(), events).map(|progress| progress.samples.len()),
            Some(3)
        );
    }

    const BUSY: [u8; 6] = [0x00, 0x00, 0x01, 0x02, 0x00, 0x00];
    const RECEIVED: [u8; 6] = [0x00, 0x00, 0x01, 0x00, 0x00, 0x00];
    const TWO_PACKETS: [u8; 6] = [0x00, 0x00, 0x00, 0x00, 0x02, 0x00];
    const BIND_ACCEPTED_PACKETS: [&[u8]; 2] = [
        &[
            0x01, 0x00, 0x08, 0x11, 0x1A, 0x19, 0x12, 0x17, 0x08, 0x01, 0x18, 0x00, 0x2A, 0x11,
            0x43, 0x30, 0x3A, 0x46, 0x46, 0x3A,
        ],
        &[
            0x02, 0x00, 0x45, 0x45, 0x3A, 0x30, 0x30, 0x3A, 0x30, 0x30, 0x3A, 0x30, 0x31,
        ],
    ];
    /// A spot temperature, a night of sleep, sleep HRV, spot heart rates and a spot SpO2; the sync takes the odd ones.
    const LIST_PACKETS: [&[u8]; 5] = [
        &[
            0x01, 0x00, 0x08, 0x70, 0x4A, 0x4D, 0x12, 0x4B, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA,
            0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10,
        ],
        &[
            0x02, 0x00, 0x09, 0x0A, 0x15, 0x0A, 0x0B, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1C,
            0x20, 0x17, 0x28, 0x1E, 0x10, 0x01,
        ],
        &[
            0x03, 0x00, 0x1A, 0x04, 0x08, 0x01, 0x10, 0x64, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA,
            0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10,
        ],
        &[
            0x04, 0x00, 0x1B, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D,
            0x10, 0x03, 0x0A, 0x0B, 0x0A, 0x07,
        ],
        &[
            0x05, 0x00, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10, 0x05,
        ],
    ];
    const SLEEP_RECORD_PACKETS: [&[u8]; 4] = [
        &[
            0x01, 0x00, 0x08, 0x71, 0x4A, 0x42, 0x2A, 0x40, 0x0A, 0x15, 0x0A, 0x0B, 0x08, 0xEA,
            0x0F, 0x10, 0x0B, 0x18, 0x1C, 0x20,
        ],
        &[
            0x02, 0x00, 0x17, 0x28, 0x1E, 0x10, 0x01, 0x1A, 0x04, 0x08, 0x01, 0x10, 0x64, 0x10,
            0xA0, 0xAD, 0xAC, 0xD8, 0x06, 0x18,
        ],
        &[
            0x03, 0x00, 0x90, 0xF2, 0xAD, 0xD8, 0x06, 0x72, 0x19, 0x0A, 0x0A, 0x08, 0xA0, 0xAD,
            0xAC, 0xD8, 0x06, 0x10, 0x3C, 0x18,
        ],
        &[
            0x04, 0x00, 0x01, 0x0A, 0x0B, 0x08, 0xB0, 0xC9, 0xAC, 0xD8, 0x06, 0x10, 0xE8, 0x02,
            0x18, 0x02, 0x78, 0x01,
        ],
    ];
    const SPOT_HEART_RATE_RECORD_PACKETS: [&[u8]; 3] = [
        &[
            0x01, 0x00, 0x08, 0x71, 0x4A, 0x25, 0x3A, 0x23, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA,
            0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10,
        ],
        &[
            0x02, 0x00, 0x03, 0x12, 0x14, 0x0A, 0x08, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10,
            0x48, 0x0A, 0x08, 0x08, 0xB8, 0xB8,
        ],
        &[0x03, 0x00, 0xAE, 0xD8, 0x06, 0x10, 0x4B],
    ];
    const SPOT_SPO2_RECORD_PACKETS: [&[u8]; 2] = [
        &[
            0x01, 0x00, 0x08, 0x71, 0x4A, 0x1B, 0x4A, 0x19, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA,
            0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10,
        ],
        &[
            0x02, 0x00, 0x05, 0x12, 0x0A, 0x0A, 0x08, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10,
            0x61,
        ],
    ];
    const SLEEP_REQUEST_PACKETS: [&[u8]; 2] = [
        &[
            0x01, 0x00, 0x08, 0x71, 0x4A, 0x17, 0x0A, 0x15, 0x0A, 0x0B, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1C, 0x20, 0x17, 0x28,
        ],
        &[
            0x02, 0x00, 0x1E, 0x10, 0x01, 0x1A, 0x04, 0x08, 0x01, 0x10, 0x64,
        ],
    ];
    const SLEEP_CONFIRM_PACKETS: [&[u8]; 2] = [
        &[
            0x01, 0x00, 0x08, 0x73, 0x4A, 0x17, 0x0A, 0x15, 0x0A, 0x0B, 0x08, 0xEA, 0x0F, 0x10,
            0x0B, 0x18, 0x1C, 0x20, 0x17, 0x28,
        ],
        &[
            0x02, 0x00, 0x1E, 0x10, 0x01, 0x1A, 0x04, 0x08, 0x01, 0x10, 0x64,
        ],
    ];
    const SPOT_HEART_RATE_CONFIRM_PACKET: [u8; 19] = [
        0x01, 0x00, 0x08, 0x73, 0x4A, 0x0D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x03,
    ];
    const SPOT_SPO2_CONFIRM_PACKET: [u8; 19] = [
        0x01, 0x00, 0x08, 0x73, 0x4A, 0x0D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x05,
    ];
    const BASIC_DATA_PUSH_PACKET: [u8; 5] = [0x01, 0x00, 0x08, 0xA5, 0x01];
    const RECORD_INSTANT: u32 = 1_795_919_400;

    /// The watch sends a reply as a count header then its packets, each labelled for the transcript.
    fn pushed(label: &str, packets: &[&[u8]]) -> Vec<(String, Event)> {
        let header = [0x00, 0x00, 0x00, 0x00, packets.len() as u8, 0x00];
        let last = packets.len() - 1;
        let packets = packets.iter().enumerate().map(|(index, packet)| {
            let name = if index == last {
                label.to_owned()
            } else {
                format!("{label} packet")
            };
            (name, notified(REPLIES, packet))
        });
        std::iter::once((format!("{label} header"), notified(REPLIES, &header)))
            .chain(packets)
            .collect()
    }

    fn conversation_events() -> Vec<(String, Event)> {
        let event = |label: &str, event| vec![(label.to_owned(), event)];
        let control = |label: &str, frame: &[u8]| event(label, notified(COMMANDS, frame));
        [
            event(
                "connected",
                Event::Connected {
                    characteristics: vec![BASE_NOTIFY, SPORT_RECORDS, COMMANDS, REPLIES],
                },
            ),
            event("subscribed", Event::Subscribed(REPLIES)),
            event("subscribed", Event::Subscribed(COMMANDS)),
            event("subscribed", Event::Subscribed(SPORT_RECORDS)),
            event("subscribed", Event::Subscribed(BASE_NOTIFY)),
            event("written", Event::Written(COMMANDS)),
            control("mtu ready", &READY),
            control("mtu done", &DONE),
            pushed("mtu reply", &[&[0x01, 0x00, 0x08, 0x00, 0x10, 0x17]]),
            control("inquiry ready", &READY),
            control("inquiry done", &DONE),
            pushed("binding status", &[&[0x01, 0x00, 0x08, 0x10, 0x1A, 0x00]]),
            control("bind check ready", &READY),
            pushed("bind accepted", &BIND_ACCEPTED_PACKETS),
            control("bind result ready", &READY),
            control("bind result done", &DONE),
            control("clock ready", &READY),
            control("clock done", &DONE),
            control("list ready", &READY),
            control("list done", &DONE),
            pushed("list", &LIST_PACKETS),
            control("watch busy", &BUSY),
            control("sleep request ready", &READY),
            pushed("basic data push", &[&BASIC_DATA_PUSH_PACKET]),
            event("sport packet", notified(SPORT_RECORDS, &ONE_PACKET)),
            control("sleep request done", &DONE),
            pushed("sleep record", &SLEEP_RECORD_PACKETS),
            control("sleep confirm ready", &READY),
            control("sleep confirm done", &DONE),
            control("heart rate request ready", &READY),
            pushed("heart rate record", &SPOT_HEART_RATE_RECORD_PACKETS),
            control("heart rate request done", &DONE),
            control("heart rate confirm ready", &READY),
            control("heart rate confirm done", &DONE),
            control("spo2 request ready", &READY),
            control("spo2 request done", &DONE),
            pushed("spo2 record", &SPOT_SPO2_RECORD_PACKETS),
            control("spo2 confirm ready", &READY),
            control("spo2 confirm done", &DONE),
        ]
        .concat()
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse(session: &mut ZhApricotSession) -> Result<Vec<(String, Progress)>, String> {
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

    fn transcript() -> Result<Vec<(String, Progress)>, String> {
        converse(&mut ZhApricotSession::new(unbound()))
    }

    fn requests_after(label: &str) -> Option<Vec<Request>> {
        transcript()
            .ok()?
            .into_iter()
            .find(|(event, _)| event == label)
            .map(|(_, progress)| progress.requests)
    }

    fn commands(packets: &[&[u8]]) -> Vec<Request> {
        packets.iter().map(|packet| command(packet)).collect()
    }

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    #[test]
    fn conversation_subscribes_to_what_the_watch_has_then_announces_the_mtu_request() {
        assert_eq!(
            requests_after("connected"),
            Some(vec![
                Request::Subscribe(REPLIES),
                Request::Subscribe(COMMANDS),
                Request::Subscribe(SPORT_RECORDS),
                Request::Subscribe(BASE_NOTIFY),
                command(&ONE_PACKET),
            ])
        );
    }

    #[test]
    fn conversation_acknowledges_a_reply_before_announcing_the_next_command() {
        assert_eq!(
            requests_after("bind accepted"),
            Some(vec![reply_ack(&RECEIVED), command(&TWO_PACKETS)])
        );
    }

    #[test]
    fn conversation_requests_the_first_synced_record_by_echoing_its_id() {
        assert_eq!(
            requests_after("sleep request ready"),
            Some(commands(&SLEEP_REQUEST_PACKETS))
        );
    }

    #[test]
    fn conversation_retries_the_request_3_s_after_the_watch_is_busy() {
        assert_eq!(
            requests_after("watch busy"),
            Some(vec![
                Request::Pause {
                    milliseconds: 3_000
                },
                command(&TWO_PACKETS)
            ])
        );
    }

    #[test]
    fn conversation_confirms_each_record_by_echoing_its_id() {
        assert_eq!(
            requests_after("sleep confirm ready"),
            Some(commands(&SLEEP_CONFIRM_PACKETS))
        );
    }

    #[test]
    fn conversation_holds_a_confirm_until_the_watch_is_done_with_the_request() {
        let held = ["heart rate record", "heart rate confirm ready"].map(requests_after);

        assert_eq!(
            held,
            [
                Some(vec![reply_ack(&RECEIVED)]),
                Some(vec![command(&SPOT_HEART_RATE_CONFIRM_PACKET)])
            ]
        );
    }

    #[test]
    fn conversation_only_acknowledges_what_the_sync_does_not_use() {
        let ignored = ["basic data push header", "basic data push", "sport packet"];

        assert_eq!(
            ignored.map(requests_after),
            [
                Some(vec![reply_ack(&READY)]),
                Some(vec![reply_ack(&RECEIVED)]),
                Some(Vec::new())
            ]
        );
    }

    #[test]
    fn conversation_writes_the_last_confirm_before_finishing() {
        assert_eq!(
            requests_after("spo2 confirm ready"),
            Some(vec![command(&SPOT_SPO2_CONFIRM_PACKET)])
        );
    }

    #[test]
    fn conversation_finishes_once_the_watch_is_done_with_the_last_confirm() {
        let last = transcript()
            .ok()
            .and_then(|transcript| transcript.last().cloned());

        assert_eq!(
            last,
            Some((
                "spo2 confirm done".to_owned(),
                Progress {
                    finished: true,
                    ..Progress::default()
                }
            ))
        );
    }

    #[test]
    fn conversation_keeps_the_token_of_the_new_bind() {
        let mut session = ZhApricotSession::new(unbound());
        let _ = converse(&mut session);

        assert_eq!(session.saved_state(), Some(token().to_saved_state()));
    }

    #[test]
    fn conversation_turns_sleep_and_spot_records_into_samples() {
        let samples = transcript().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let heart_rate = |bpm| Measurement::HeartRate { bpm };

        assert_eq!(
            samples,
            Ok(vec![
                sample(
                    1_795_888_800,
                    1_795_892_400,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    1_795_892_400,
                    1_795_914_000,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(RECORD_INSTANT, RECORD_INSTANT, heart_rate(72)),
                sample(1_795_923_000, 1_795_923_000, heart_rate(75)),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::OxygenSaturation { percent: 97 }
                ),
            ])
        );
    }

    /// Steps, heart rate, SpO2, stress, spot stress, temperature and a spot temperature, all on 29 November.
    const ALL_DAY_LIST: [u8; 95] = [
        0x08, 0x70, 0x4A, 0x5B, 0x12, 0x59, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10, 0x02,
        0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10, 0x04, 0x0A, 0x0B,
        0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10, 0x06, 0x0A, 0x0B, 0x0A, 0x07,
        0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10, 0x07, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA,
        0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10, 0x08, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10,
        0x0B, 0x18, 0x1D, 0x10, 0x09,
    ];
    /// Hourly steps (100 from midnight, none, then 250), half-hourly metres (80, none, then 8) and two-hourly
    /// kilocalories (none, then 12).
    const STEPS_RECORD: [u8; 45] = [
        0x08, 0x71, 0x4A, 0x29, 0x22, 0x27, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x3C, 0x1A, 0x06, 0x00, 0x64, 0x00, 0x00, 0x00, 0xFA, 0x20, 0x1E, 0x2A,
        0x06, 0x00, 0x50, 0x00, 0x00, 0x00, 0x08, 0x30, 0x78, 0x3A, 0x04, 0x00, 0x00, 0x00, 0x0C,
    ];
    /// Five-minute slots: 72, no reading twice, then 75.
    const HEART_RATE_RECORD: [u8; 29] = [
        0x08, 0x71, 0x4A, 0x19, 0x32, 0x17, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x02, 0x10, 0x05, 0x1A, 0x04, 0x48, 0xFF, 0x00, 0x4B, 0x30, 0x3A,
    ];
    /// Ten-minute slots: no reading, then 97 %.
    const SPO2_RECORD: [u8; 25] = [
        0x08, 0x71, 0x4A, 0x15, 0x42, 0x13, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x04, 0x10, 0x0A, 0x1A, 0x02, 0x00, 0x61,
    ];
    /// Frequency version 1, so 43 200 s slots: 40, then no reading.
    const STRESS_RECORD: [u8; 29] = [
        0x08, 0x71, 0x4A, 0x19, 0x52, 0x17, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x06, 0x10, 0xC0, 0xD1, 0x02, 0x1A, 0x02, 0x28, 0x00, 0x38, 0x01,
    ];
    /// A score of 0, which the vendor skips, then 55.
    const SPOT_STRESS_RECORD: [u8; 39] = [
        0x08, 0x71, 0x4A, 0x23, 0x5A, 0x21, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x07, 0x12, 0x12, 0x0A, 0x06, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x0A,
        0x08, 0x08, 0xB8, 0xB8, 0xAE, 0xD8, 0x06, 0x10, 0x37,
    ];
    /// Half-hour slots: 34.24, no reading, then 34.25 degrees.
    const TEMPERATURE_RECORD: [u8; 29] = [
        0x08, 0x71, 0x4A, 0x19, 0x62, 0x17, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x08, 0x10, 0x1E, 0x1A, 0x06, 0x0D, 0x60, 0x00, 0x00, 0x0D, 0x61,
    ];
    const TEMPERATURE_CONFIRM_PACKET: [u8; 19] = [
        0x01, 0x00, 0x08, 0x73, 0x4A, 0x0D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x08,
    ];

    const REPLY_PACKET_DATA: usize = 18;

    /// A reply cut into packets of the 23-byte MTU behind its count header.
    fn replied(sewear: &[u8]) -> Vec<Event> {
        let packets: Vec<Vec<u8>> = (1u16..)
            .zip(sewear.chunks(REPLY_PACKET_DATA))
            .map(|(index, data)| [&index.to_le_bytes()[..], data].concat())
            .collect();
        let header = [0x00, 0x00, 0x00, 0x00, packets.len() as u8, 0x00];
        std::iter::once(notified(REPLIES, &header))
            .chain(packets.iter().map(|packet| notified(REPLIES, packet)))
            .collect()
    }

    /// Each record is requested, sent and confirmed in list order; the spot temperature is never asked for.
    fn all_day_events() -> Vec<(String, Event)> {
        let labelled = |label: &str, events: Vec<Event>| -> Vec<(String, Event)> {
            events
                .into_iter()
                .map(|event| (label.to_owned(), event))
                .collect()
        };
        let fetched = |name: &str, record: &[u8]| {
            [
                labelled(&format!("{name} request"), delivered()),
                labelled(&format!("{name} record"), replied(record)),
                labelled(
                    &format!("{name} confirm ready"),
                    vec![notified(COMMANDS, &READY)],
                ),
                labelled(
                    &format!("{name} confirm done"),
                    vec![notified(COMMANDS, &DONE)],
                ),
            ]
            .concat()
        };
        [
            labelled("clock set", clock_set()),
            labelled("list delivered", delivered()),
            labelled("list", replied(&ALL_DAY_LIST)),
            fetched("steps", &STEPS_RECORD),
            fetched("heart rate", &HEART_RATE_RECORD),
            fetched("spo2", &SPO2_RECORD),
            fetched("stress", &STRESS_RECORD),
            fetched("spot stress", &SPOT_STRESS_RECORD),
            fetched("temperature", &TEMPERATURE_RECORD),
        ]
        .concat()
    }

    fn all_day_transcript() -> Result<Vec<(String, Progress)>, String> {
        let mut session = ZhApricotSession::new(bound());
        all_day_events()
            .into_iter()
            .map(|(label, event)| {
                session
                    .handle(event)
                    .map(|progress| (label.clone(), progress))
                    .map_err(|error| format!("{label}: {error}"))
            })
            .collect()
    }

    #[test]
    fn all_day_conversation_confirms_the_last_record_by_echoing_its_id() {
        let confirm = all_day_transcript().ok().and_then(|transcript| {
            transcript
                .into_iter()
                .find(|(label, _)| label == "temperature confirm ready")
                .map(|(_, progress)| progress.requests)
        });

        assert_eq!(confirm, Some(vec![command(&TEMPERATURE_CONFIRM_PACKET)]));
    }

    #[test]
    fn all_day_conversation_finishes_once_the_watch_is_done_with_the_last_confirm() {
        let last = all_day_transcript()
            .ok()
            .and_then(|transcript| transcript.last().cloned());

        assert_eq!(
            last,
            Some((
                "temperature confirm done".to_owned(),
                Progress {
                    finished: true,
                    ..Progress::default()
                }
            ))
        );
    }

    #[test]
    fn all_day_conversation_turns_activity_vitals_stress_and_temperature_into_samples() {
        let samples = all_day_transcript().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });

        assert_eq!(
            samples,
            Ok(vec![
                sample(1_795_890_600, 1_795_894_200, Measurement::StepCount(100)),
                sample(1_795_897_800, 1_795_901_400, Measurement::StepCount(250)),
                sample(
                    1_795_890_600,
                    1_795_892_400,
                    Measurement::Distance { meters: 80 }
                ),
                sample(
                    1_795_894_200,
                    1_795_896_000,
                    Measurement::Distance { meters: 8 }
                ),
                sample(
                    1_795_897_800,
                    1_795_905_000,
                    Measurement::ActiveEnergy { joules: 50_208 }
                ),
                sample(
                    1_795_890_600,
                    1_795_890_900,
                    Measurement::HeartRate { bpm: 72 }
                ),
                sample(
                    1_795_891_500,
                    1_795_891_800,
                    Measurement::HeartRate { bpm: 75 }
                ),
                sample(
                    1_795_890_600,
                    1_795_977_000,
                    Measurement::RestingHeartRate { bpm: 58 }
                ),
                sample(
                    1_795_891_200,
                    1_795_891_800,
                    Measurement::OxygenSaturation { percent: 97 }
                ),
                sample(
                    1_795_890_600,
                    1_795_933_800,
                    Measurement::Stress { score: 40 }
                ),
                sample(
                    1_795_923_000,
                    1_795_923_000,
                    Measurement::Stress { score: 55 }
                ),
                sample(
                    1_795_890_600,
                    1_795_892_400,
                    Measurement::SkinTemperature { deci_celsius: 342 }
                ),
                sample(
                    1_795_894_200,
                    1_795_896_000,
                    Measurement::SkinTemperature { deci_celsius: 343 }
                ),
            ])
        );
    }

    /// One stored ECG, recorded at 08:30:15 on 29 November.
    const STORED_ECG_LIST: [u8; 25] = [
        0x08, 0x70, 0x4A, 0x15, 0x12, 0x13, 0x0A, 0x11, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x20, 0x08, 0x28, 0x1E, 0x30, 0x0F, 0x10, 0x0A,
    ];
    const ECG_UPLOAD_STARTED: [u8; 9] = [0x08, 0x71, 0x4A, 0x05, 0x82, 0x01, 0x02, 0x10, 0x01];
    /// 258, then -200.
    const ECG_SAMPLES: [u8; 15] = [
        0x08, 0x71, 0x4A, 0x0B, 0x82, 0x01, 0x08, 0x10, 0x02, 0x22, 0x04, 0x01, 0x02, 0xFF, 0x38,
    ];
    /// 127.
    const MORE_ECG_SAMPLES: [u8; 13] = [
        0x08, 0x71, 0x4A, 0x09, 0x82, 0x01, 0x06, 0x10, 0x02, 0x22, 0x02, 0x00, 0x7F,
    ];
    const ECG_UPLOAD_ENDED: [u8; 28] = [
        0x08, 0x71, 0x4A, 0x18, 0x82, 0x01, 0x15, 0x0A, 0x11, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10,
        0x0B, 0x18, 0x1D, 0x20, 0x08, 0x28, 0x1E, 0x30, 0x0F, 0x10, 0x0A, 0x10, 0x03,
    ];

    /// The record is requested, uploaded over four replies and confirmed.
    fn stored_ecg_events() -> Vec<Event> {
        [
            clock_set(),
            delivered(),
            replied(&STORED_ECG_LIST),
            delivered(),
            replied(&ECG_UPLOAD_STARTED),
            replied(&ECG_SAMPLES),
            replied(&MORE_ECG_SAMPLES),
            replied(&ECG_UPLOAD_ENDED),
            delivered(),
        ]
        .concat()
    }

    #[test]
    fn stored_ecg_conversation_turns_a_listed_stored_ecg_into_one_recording() {
        let mut session = ZhApricotSession::new(bound());
        let recordings = stored_ecg_events()
            .into_iter()
            .map(|event| {
                session
                    .handle(event)
                    .map(|progress| progress.ecg_recordings)
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|recordings| recordings.concat());

        assert_eq!(
            recordings.ok(),
            Some(vec![EcgRecording {
                start: UnixSeconds(1_795_921_215),
                sample_rate_hz: 250,
                raw_samples: vec![258, -200, 127],
                microvolts_per_unit: None,
            }])
        );
    }

    const HEART_RATE_72: [u8; 10] = [0x08, 0xDD, 0x05, 0x7A, 0x05, 0xBA, 0x02, 0x02, 0x10, 0x48];
    const HEART_RATE_0: [u8; 10] = [0x08, 0xDD, 0x05, 0x7A, 0x05, 0xBA, 0x02, 0x02, 0x10, 0x00];
    const BASIC_DATA_1234_STEPS: [u8; 10] =
        [0x08, 0xA5, 0x01, 0x62, 0x05, 0x22, 0x03, 0x08, 0xD2, 0x09];
    const ECG_ANSWER_OK: [u8; 8] = [0x08, 0x64, 0x42, 0x04, 0x32, 0x02, 0x10, 0x00];
    const ECG_ANSWER_BUSY: [u8; 8] = [0x08, 0x64, 0x42, 0x04, 0x32, 0x02, 0x10, 0x01];
    const ECG_STARTED: [u8; 8] = [0x08, 0x65, 0x42, 0x04, 0x32, 0x02, 0x08, 0x01];
    const ECG_ENDED: [u8; 8] = [0x08, 0x65, 0x42, 0x04, 0x32, 0x02, 0x08, 0x03];
    const LIVE_ECG_SAMPLES: [u8; 12] = [
        0x08, 0x66, 0x42, 0x08, 0x32, 0x06, 0x2A, 0x04, 0x01, 0x02, 0xFF, 0x38,
    ];
    const ECG_REQUEST_PACKET: [u8; 10] =
        [0x01, 0x00, 0x08, 0x64, 0x42, 0x04, 0x32, 0x02, 0x08, 0x00];
    const ECG_END_PACKET: [u8; 10] = [0x01, 0x00, 0x08, 0x64, 0x42, 0x04, 0x32, 0x02, 0x08, 0x03];
    const HEART_RATE_ON_PACKET: [u8; 12] = [
        0x01, 0x00, 0x08, 0xDB, 0x05, 0x7A, 0x05, 0xB2, 0x02, 0x02, 0x08, 0x01,
    ];
    const HEART_RATE_OFF_PACKET: [u8; 12] = [
        0x01, 0x00, 0x08, 0xDB, 0x05, 0x7A, 0x05, 0xB2, 0x02, 0x02, 0x08, 0x00,
    ];
    const BASIC_DATA_START_PACKET: [u8; 9] = [0x01, 0x00, 0x08, 0xA4, 0x01, 0x62, 0x02, 0x18, 0x00];
    const LOCAL_MIDNIGHT: UnixSeconds = UnixSeconds(1_795_977_000);

    fn session_clock() -> UnixSeconds {
        UnixSeconds(1_796_000_000)
    }

    fn live_settings(measurement: LiveMeasurement) -> LiveSettings {
        LiveSettings {
            measurement,
            clock: session_clock,
        }
    }

    fn live_session_after(
        measurement: LiveMeasurement,
        events: Vec<Event>,
    ) -> Result<ZhApricotSession, SessionError> {
        let mut session = ZhApricotSession::live(bound(), live_settings(measurement))?;
        play(&mut session, events)?;
        Ok(session)
    }

    /// The clock is set and the watch is ready for the command that starts the measurement.
    fn start_ready() -> Vec<Event> {
        [clock_set(), vec![notified(COMMANDS, &READY)]].concat()
    }

    fn streaming() -> Vec<Event> {
        [start_ready(), vec![notified(COMMANDS, &DONE)]].concat()
    }

    fn live_progress(
        measurement: LiveMeasurement,
        events: Vec<Event>,
    ) -> Result<Progress, SessionError> {
        play(
            &mut ZhApricotSession::live(bound(), live_settings(measurement))?,
            events,
        )
    }

    fn live_samples(measurement: LiveMeasurement, push: &[u8]) -> Option<Vec<Sample>> {
        let events = [streaming(), reply(push)].concat();
        Some(live_progress(measurement, events).ok()?.samples)
    }

    fn live_recordings(events: Vec<Event>) -> Option<Vec<EcgRecording>> {
        let events = [streaming(), events].concat();
        Some(
            live_progress(LiveMeasurement::Ecg, events)
                .ok()?
                .ecg_recordings,
        )
    }

    fn ecg_started() -> Vec<Event> {
        [reply(&ECG_ANSWER_OK), reply(&ECG_STARTED)].concat()
    }

    #[test]
    fn starts_the_live_heart_rate_once_the_watch_is_done_with_the_clock() {
        let progress = live_progress(LiveMeasurement::HeartRate, start_ready());

        assert_eq!(
            progress.map(|progress| progress.requests).ok(),
            Some(vec![command(&HEART_RATE_ON_PACKET)])
        );
    }

    #[test]
    fn dates_a_live_heart_rate_by_the_clock() {
        assert_eq!(
            live_samples(LiveMeasurement::HeartRate, &HEART_RATE_72),
            Some(vec![Sample {
                start: session_clock(),
                end: session_clock(),
                measurement: Measurement::HeartRate { bpm: 72 },
            }])
        );
    }

    #[test]
    fn skips_a_live_heart_rate_of_zero() {
        assert_eq!(
            live_samples(LiveMeasurement::HeartRate, &HEART_RATE_0),
            Some(vec![])
        );
    }

    #[test]
    fn ignores_a_basic_data_report_without_totals() {
        assert_eq!(
            live_samples(LiveMeasurement::Activity, &[0x08, 0xA5, 0x01]),
            Some(vec![])
        );
    }

    #[test]
    fn starts_the_basic_data_report_for_activity() {
        let progress = live_progress(LiveMeasurement::Activity, start_ready());

        assert_eq!(
            progress.map(|progress| progress.requests).ok(),
            Some(vec![command(&BASIC_DATA_START_PACKET)])
        );
    }

    #[test]
    fn spans_todays_steps_from_local_midnight_to_now() {
        assert_eq!(
            live_samples(LiveMeasurement::Activity, &BASIC_DATA_1234_STEPS),
            Some(vec![Sample {
                start: LOCAL_MIDNIGHT,
                end: session_clock(),
                measurement: Measurement::StepCount(1234),
            }])
        );
    }

    #[test]
    fn requests_the_ecg_measurement_once_the_watch_is_done_with_the_clock() {
        let progress = live_progress(LiveMeasurement::Ecg, start_ready());

        assert_eq!(
            progress.map(|progress| progress.requests).ok(),
            Some(vec![command(&ECG_REQUEST_PACKET)])
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_ecg_request() {
        let events = [streaming(), reply(&ECG_ANSWER_BUSY)].concat();
        let failure = live_progress(LiveMeasurement::Ecg, events)
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned());

        assert_eq!(failure, Some(Error::EcgRefused { respond: 1 }));
    }

    #[test]
    fn turns_each_ecg_notification_into_a_recording_from_the_first_piece() {
        let recordings = live_recordings([ecg_started(), reply(&LIVE_ECG_SAMPLES)].concat());

        assert_eq!(
            recordings,
            Some(vec![EcgRecording {
                start: session_clock(),
                sample_rate_hz: 250,
                raw_samples: vec![258, -200],
                microvolts_per_unit: None,
            }])
        );
    }

    #[test]
    fn ignores_ecg_samples_before_the_watch_starts_the_measurement() {
        let recordings =
            live_recordings([reply(&ECG_ANSWER_OK), reply(&LIVE_ECG_SAMPLES)].concat());

        assert_eq!(recordings, Some(vec![]));
    }

    #[test]
    fn ignores_ecg_samples_after_the_watch_ends_the_measurement() {
        let events = [ecg_started(), reply(&ECG_ENDED), reply(&LIVE_ECG_SAMPLES)].concat();

        assert_eq!(live_recordings(events), Some(vec![]));
    }

    #[test]
    fn ends_the_ecg_when_the_watch_ends_it() {
        let events = [
            streaming(),
            ecg_started(),
            reply(&ECG_ENDED),
            vec![notified(COMMANDS, &READY)],
        ]
        .concat();
        let progress = live_progress(LiveMeasurement::Ecg, events);

        assert_eq!(
            progress.map(|progress| progress.requests).ok(),
            Some(vec![command(&ECG_END_PACKET)])
        );
    }

    #[test]
    fn finishes_once_the_watch_is_done_with_the_end_it_sent_for_the_ecg() {
        let events = [streaming(), ecg_started(), reply(&ECG_ENDED), delivered()].concat();
        let progress = live_progress(LiveMeasurement::Ecg, events);

        assert_eq!(progress.map(|progress| progress.finished).ok(), Some(true));
    }

    #[test]
    fn keeps_streaming_when_a_reply_answers_another_command() {
        let events = [streaming(), reply(&[0x08, 0x21])].concat();
        let progress = live_progress(LiveMeasurement::HeartRate, events);

        assert_eq!(progress.map(|progress| progress.finished).ok(), Some(false));
    }

    #[test]
    fn sends_the_stop_once_stopped_while_streaming() {
        let mut session = live_session_after(LiveMeasurement::HeartRate, streaming())
            .expect("the handshake goes through");
        session.stop().expect("the stop is accepted");

        assert_eq!(
            session
                .handle(notified(COMMANDS, &READY))
                .map(|progress| progress.requests)
                .ok(),
            Some(vec![command(&HEART_RATE_OFF_PACKET)])
        );
    }

    #[test]
    fn finishes_once_the_watch_is_done_with_the_stop() {
        let mut session = live_session_after(LiveMeasurement::HeartRate, streaming())
            .expect("the handshake goes through");
        session.stop().expect("the stop is accepted");
        play(&mut session, vec![notified(COMMANDS, &READY)]).expect("the stop goes out");

        assert_eq!(
            session
                .handle(notified(COMMANDS, &DONE))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_before_streaming() {
        let stopped = live_session_after(LiveMeasurement::HeartRate, connected())
            .and_then(|mut session| session.stop());

        assert_eq!(stopped.map(|progress| progress.finished).ok(), Some(true));
    }

    #[test]
    fn refuses_a_live_measurement_it_cannot_stream() {
        let refused = ZhApricotSession::live(bound(), live_settings(LiveMeasurement::Stress));

        assert_eq!(
            refused.err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }

    fn advancing_clock() -> UnixSeconds {
        static SECONDS: AtomicU32 = AtomicU32::new(1_796_000_000);
        UnixSeconds(SECONDS.fetch_add(1, Ordering::Relaxed))
    }

    #[test]
    fn keeps_the_start_of_the_first_piece_on_every_later_piece() {
        let live = LiveSettings {
            measurement: LiveMeasurement::Ecg,
            clock: advancing_clock,
        };
        let mut session = ZhApricotSession::live(bound(), live).expect("ecg streams");
        let events = [streaming(), ecg_started(), reply(&LIVE_ECG_SAMPLES)].concat();
        let first = play(&mut session, events).map(|progress| progress.ecg_recordings);
        let second =
            play(&mut session, reply(&LIVE_ECG_SAMPLES)).map(|progress| progress.ecg_recordings);

        assert_eq!(
            first.ok().map(|pieces| pieces[0].start),
            second.ok().map(|pieces| pieces[0].start)
        );
    }
}
