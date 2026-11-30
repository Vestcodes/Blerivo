use super::link::{
    COMMANDS, HEALTH_NOTIFY, NOTIFY, Replies, Reply, characteristic, write, write_long,
};
use super::live::{LiveStream, live_data_request};
use super::state::{Pairing, ResumeOffsets, SyncState};
use super::sync::{EarlierDays, HealthSync};
use super::{
    BindReply, ChallengeCode, Error, LongFrame, ShortFrame, TimeZoneFormat, bind_request,
    decode_bind_reply, decode_encrypted_auth_reply, decode_encrypted_code, decode_time_zone_format,
    encrypted_auth_request, encrypted_code_request, extended_function_table_request,
    function_table_request, has_extended_function_table, is_bind_refusal, set_time_request,
    transfer_abort_status,
};
use crate::readings::Sample;
use crate::session::{
    Characteristic, Event, LiveSettings, Progress, Request, SavedState, Session, SessionError,
    UnsupportedMeasurement,
};
use crate::time::{LocalDateTime, UtcOffset};

const REQUIRED_CHARACTERISTICS: [u16; 3] = [COMMANDS, NOTIFY, HEALTH_NOTIFY];
const SUBSCRIPTION_ORDER: [u16; 2] = [NOTIFY, HEALTH_NOTIFY];

/// What the phone knows before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now; sent in the format the watch's function table reports.
    pub offset: UtcOffset,
    pub pairing: Pairing,
    /// The offsets the last sync saved; none before the first.
    pub resume_offsets: Option<ResumeOffsets>,
    pub earlier_days: EarlierDays,
}

/// One IDO V3 sync: bind or answer the challenge, read the function tables, set the clock, then pull the stored
/// SpO2, sleep, steps, blood pressure and heart rate.
pub struct IdoSession {
    config: SessionConfig,
    purpose: Purpose,
    replies: Replies,
    step: Step,
    bound_as: Pairing,
    resume_offsets: ResumeOffsets,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveStream),
}

enum Step {
    AwaitingServices,
    Binding,
    FetchingChallenge,
    AnsweringChallenge(Vec<u8>),
    ReadingFunctionTable,
    ReadingExtendedFunctionTable,
    SettingClock(Vec<u8>),
    Syncing(HealthSync),
    Polling(LiveStream),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl IdoSession {
    pub fn new(mut config: SessionConfig) -> Self {
        let resume_offsets =
            ResumeOffsets::for_today(config.resume_offsets.take(), config.now.date());
        IdoSession {
            bound_as: config.pairing,
            config,
            purpose: Purpose::History,
            replies: Replies::default(),
            step: Step::AwaitingServices,
            resume_offsets,
        }
    }

    /// Polls the watch once for today's steps or its current heart rate, after the same handshake and clock.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let purpose = Purpose::Live(LiveStream::new(live, config.offset)?);
        Ok(IdoSession {
            purpose,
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
            Pairing::Bound => read_function_table(),
        }
    }

    fn read_extended_table_or_set_clock(&self, function_table: &[u8]) -> (Step, Request) {
        if has_extended_function_table(function_table) {
            read_extended_function_table()
        } else {
            self.set_clock(TimeZoneFormat::WholeHours)
        }
    }

    fn set_clock(&self, zone_format: TimeZoneFormat) -> (Step, Request) {
        let request = set_time_request(self.config.now, self.config.offset, zone_format);
        (Step::SettingClock(request.clone()), write(request))
    }

    fn receive(&mut self, step: Step, notification: &[u8]) -> Advance {
        match self.replies.push(notification) {
            Some(Reply::Short(frame)) => self.take_short(step, &frame),
            Some(Reply::Long(frame)) => self.take_long(step, &frame),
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
                Ok(one_request(read_function_table()))
            }
            Step::ReadingFunctionTable if frame.answers(&function_table_request()) => Ok(
                one_request(self.read_extended_table_or_set_clock(&frame.payload)),
            ),
            Step::ReadingExtendedFunctionTable
                if frame.answers(&extended_function_table_request()) =>
            {
                let zone_format = decode_time_zone_format(&frame.payload);
                Ok(one_request(self.set_clock(zone_format)))
            }
            Step::SettingClock(sent) if frame.answers(&sent) => Ok(self.after_clock()),
            Step::Polling(stream) if frame.answers(&live_data_request()) => {
                let samples = stream.take(&frame.payload)?;
                Ok((
                    Step::Finished,
                    Progress {
                        samples,
                        ..finished()
                    },
                ))
            }
            Step::Syncing(sync) => abort_or_wait(sync, frame),
            step => unchanged(step),
        }
    }

    fn after_clock(&self) -> (Step, Progress) {
        match self.purpose {
            Purpose::History => self.start_sync(),
            Purpose::Live(stream) => (
                Step::Polling(stream),
                requesting(vec![write(live_data_request())]),
            ),
        }
    }

    fn start_sync(&self) -> (Step, Progress) {
        let sync = HealthSync::new(self.config.offset, self.config.earlier_days);
        self.syncing(sync, Vec::new())
    }

    fn take_long(&mut self, step: Step, frame: &LongFrame) -> Advance {
        match step {
            Step::Syncing(mut sync) => match sync.take(frame, &mut self.resume_offsets)? {
                Some(samples) => Ok(self.syncing(sync, samples)),
                None => unchanged(Step::Syncing(sync)),
            },
            step => unchanged(step),
        }
    }

    fn syncing(&self, sync: HealthSync, samples: Vec<Sample>) -> (Step, Progress) {
        match sync.request(&self.resume_offsets) {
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

    fn bound(&mut self, reply: BindReply) -> Advance {
        match reply {
            BindReply::Bound => {
                self.bound_as = Pairing::Bound;
                Ok(one_request(read_function_table()))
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
        let state = SyncState {
            pairing: self.bound_as,
            resume_offsets: Some(self.resume_offsets.clone()),
        };
        state.to_saved_state()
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

fn read_function_table() -> (Step, Request) {
    (Step::ReadingFunctionTable, write(function_table_request()))
}

fn read_extended_function_table() -> (Step, Request) {
    (
        Step::ReadingExtendedFunctionTable,
        write(extended_function_table_request()),
    )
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
    use crate::session::{LiveMeasurement, Uuid};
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
        resume_offsets: None,
        earlier_days: EarlierDays::new(1),
    };
    const SET_TIME_IN_WHOLE_HOURS: [u8; 16] = [
        0x03, 0x01, 0xEA, 0x07, 0x0B, 0x1D, 0x0A, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x05,
        0x00,
    ];
    const SET_TIME_IN_HUNDREDTHS: [u8; 16] = [
        0x03, 0x01, 0xEA, 0x07, 0x0B, 0x1D, 0x0A, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x26,
        0x02,
    ];
    const FUNCTION_TABLE_REQUEST: [u8; 2] = [0x02, 0x02];
    const EXTENDED_FUNCTION_TABLE_REQUEST: [u8; 2] = [0x02, 0x07];
    const FUNCTION_TABLE_LISTING_EXTENDED_TABLE: [u8; 6] = [0x02, 0x02, 0x00, 0x00, 0x00, 0x40];
    const FUNCTION_TABLE_WITHOUT_EXTENDED_TABLE: [u8; 6] = [0x02, 0x02, 0xFF, 0xFF, 0xFF, 0xBF];
    const EXTENDED_TABLE_WITH_HUNDREDTHS: [u8; 4] = [0x02, 0x07, 0x00, 0x04];
    const EXTENDED_TABLE_WITHOUT_HUNDREDTHS: [u8; 4] = [0x02, 0x07, 0xFF, 0xFB];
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

    const LIVE_NOW_SECONDS: u32 = 1_795_928_400;
    const LOCAL_MIDNIGHT_SECONDS: u32 = 1_795_890_600;
    const LIVE_DATA_REQUEST: [u8; 2] = [0x02, 0xA0];
    const LIVE_DATA_REPLY: [u8; 19] = [
        0x02, 0xA0, 0xE1, 0x10, 0x00, 0x00, 0x20, 0x03, 0x00, 0x00, 0x30, 0x02, 0x00, 0x00, 0x58,
        0x02, 0x00, 0x00, 0x48,
    ];
    const LIVE_DATA_REPLY_WITHOUT_HEART_RATE: [u8; 19] = [
        0x02, 0xA0, 0xE1, 0x10, 0x00, 0x00, 0x20, 0x03, 0x00, 0x00, 0x30, 0x02, 0x00, 0x00, 0x58,
        0x02, 0x00, 0x00, 0x00,
    ];

    fn live_clock() -> UnixSeconds {
        UnixSeconds(LIVE_NOW_SECONDS)
    }

    fn live_session(measurement: LiveMeasurement) -> Result<IdoSession, UnsupportedMeasurement> {
        let live = LiveSettings {
            measurement,
            clock: live_clock,
        };
        IdoSession::live(paired(Pairing::Bound), live)
    }

    /// Connects a bound watch, plays the replies in order and hands back what the last one led to.
    fn live_progress_after(measurement: LiveMeasurement, replies: &[&[u8]]) -> Progress {
        let mut session = live_session(measurement).expect("a supported measurement");
        let connected = Event::Connected {
            characteristics: vec![AF6, AF7, AF2],
        };
        let mut progress = session.handle(connected).expect("the watch is connected");
        for reply in replies {
            progress = session.handle(notified(reply)).expect("the reply is taken");
        }
        progress
    }

    fn live_progress_after_poll(measurement: LiveMeasurement, poll_reply: &[u8]) -> Progress {
        live_progress_after(
            measurement,
            &[
                &FUNCTION_TABLE_WITHOUT_EXTENDED_TABLE,
                &SET_TIME_IN_WHOLE_HOURS,
                poll_reply,
            ],
        )
    }

    fn live_sample(start: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(LIVE_NOW_SECONDS),
            measurement,
        }
    }

    #[test]
    fn refuses_a_live_measurement_the_watch_cannot_stream() {
        assert_eq!(
            live_session(LiveMeasurement::Stress).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }

    #[test]
    fn polls_the_live_data_once_the_clock_is_set() {
        assert_eq!(
            live_progress_after(
                LiveMeasurement::HeartRate,
                &[
                    &FUNCTION_TABLE_WITHOUT_EXTENDED_TABLE,
                    &SET_TIME_IN_WHOLE_HOURS
                ]
            )
            .requests,
            vec![write_request(&LIVE_DATA_REQUEST)]
        );
    }

    #[test]
    fn streams_the_current_heart_rate_when_the_poll_is_answered() {
        assert_eq!(
            live_progress_after_poll(LiveMeasurement::HeartRate, &LIVE_DATA_REPLY).samples,
            vec![live_sample(
                LIVE_NOW_SECONDS,
                Measurement::HeartRate { bpm: 72 }
            )]
        );
    }

    #[test]
    fn skips_a_zero_heart_rate() {
        assert_eq!(
            live_progress_after_poll(
                LiveMeasurement::HeartRate,
                &LIVE_DATA_REPLY_WITHOUT_HEART_RATE
            )
            .samples,
            Vec::new()
        );
    }

    #[test]
    fn counts_the_steps_from_local_midnight_to_now() {
        assert_eq!(
            live_progress_after_poll(LiveMeasurement::Activity, &LIVE_DATA_REPLY).samples,
            vec![live_sample(
                LOCAL_MIDNIGHT_SECONDS,
                Measurement::StepCount(4321)
            )]
        );
    }

    #[test]
    fn finishes_when_the_poll_is_answered() {
        assert!(live_progress_after_poll(LiveMeasurement::Activity, &LIVE_DATA_REPLY).finished);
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
    fn asks_for_the_function_table_on_connect_when_bound_without_a_challenge() {
        let (_, progress) = connected_session(paired(Pairing::Bound));

        assert_eq!(
            progress.map(|progress| progress.requests[2].clone()),
            Some(write_request(&FUNCTION_TABLE_REQUEST))
        );
    }

    #[test]
    fn asks_for_the_extended_function_table_when_the_function_table_lists_one() {
        assert_eq!(
            requests_after(
                paired(Pairing::Bound),
                &[&FUNCTION_TABLE_LISTING_EXTENDED_TABLE]
            ),
            Some(vec![write_request(&EXTENDED_FUNCTION_TABLE_REQUEST)])
        );
    }

    #[test]
    fn sets_the_clock_in_whole_hours_when_the_function_table_lists_no_extended_table() {
        assert_eq!(
            requests_after(
                paired(Pairing::Bound),
                &[&FUNCTION_TABLE_WITHOUT_EXTENDED_TABLE]
            ),
            Some(vec![write_request(&SET_TIME_IN_WHOLE_HOURS)])
        );
    }

    #[test]
    fn sets_the_clock_in_hundredths_when_the_extended_table_says_so() {
        assert_eq!(
            requests_after(
                paired(Pairing::Bound),
                &[
                    &FUNCTION_TABLE_LISTING_EXTENDED_TABLE,
                    &EXTENDED_TABLE_WITH_HUNDREDTHS
                ]
            ),
            Some(vec![write_request(&SET_TIME_IN_HUNDREDTHS)])
        );
    }

    #[test]
    fn sets_the_clock_in_whole_hours_when_the_extended_table_lacks_hundredths() {
        assert_eq!(
            requests_after(
                paired(Pairing::Bound),
                &[
                    &FUNCTION_TABLE_LISTING_EXTENDED_TABLE,
                    &EXTENDED_TABLE_WITHOUT_HUNDREDTHS
                ]
            ),
            Some(vec![write_request(&SET_TIME_IN_WHOLE_HOURS)])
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
    fn asks_for_the_function_table_once_the_watch_accepts_the_answer() {
        assert_eq!(
            requests_after(UNBOUND_WATCH, &[&BIND_CHALLENGE, &[0x04, 0x05, 0x00, 0x01]]),
            Some(vec![write_request(&FUNCTION_TABLE_REQUEST)])
        );
    }

    #[test]
    fn asks_for_the_function_table_after_a_bind_without_authentication() {
        assert_eq!(
            requests_after(UNBOUND_WATCH, &[&[0x04, 0x01, 0x00, 0x00]]),
            Some(vec![write_request(&FUNCTION_TABLE_REQUEST)])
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

        assert_eq!(
            session.saved_state(),
            Some(SavedState(hex("020101ea070b1d")))
        );
    }

    fn resuming(saved_state: &str) -> SessionConfig {
        let state =
            SyncState::from_saved_state(&SavedState(hex(saved_state))).expect("a saved ido state");
        SessionConfig {
            pairing: state.pairing,
            resume_offsets: state.resume_offsets,
            ..UNBOUND_WATCH
        }
    }

    #[test]
    fn hands_back_the_offsets_saved_today_at_once() {
        let saved_today = "020201ea070b1d010300000003780000000824000000";

        assert_eq!(
            IdoSession::new(resuming(saved_today)).saved_state(),
            Some(SavedState(hex(saved_today)))
        );
    }

    #[test]
    fn drops_the_offsets_saved_on_an_earlier_date() {
        let saved_yesterday = "020101ea070b1c0103000000";

        assert_eq!(
            IdoSession::new(resuming(saved_yesterday)).saved_state(),
            Some(SavedState(hex("020101ea070b1d")))
        );
    }

    #[test]
    fn keeps_no_state_before_an_unbound_watch_answers() {
        let (session, _) = connected_session(UNBOUND_WATCH);

        assert_eq!(session.saved_state(), None);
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
                &[
                    &FUNCTION_TABLE_WITHOUT_EXTENDED_TABLE,
                    &[0x03, 0x01],
                    &[0x34, 0x02, 0x00]
                ]
            ),
            Some(Error::HealthSyncAborted { status: 0 })
        );
    }

    const AF1: Characteristic = ido_characteristic(0x0AF1);
    const HEALTH_SIZE_REQUEST: [u8; 14] = [
        0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x0B, 0x00, 0x05, 0x00, 0x02, 0x00, 0x16, 0x36,
    ];
    const SAVED_TODAY: &str = "020201ea070b1d010300000003780000000824000000";
    const TODAY_SPO2_START: &str = "33daaddaad0110000400030000010103008935";
    const TODAY_SPO2_STOP: &str = "33daaddaad011000040004000101010000cfd3";
    const TODAY_STRESS_START: &str = "33daaddaad011000040005000002010000235a";
    const TODAY_STRESS_STOP: &str = "33daaddaad011000040006000102010000f028";
    const TODAY_SLEEP_START: &str = "33daaddaad0110000400070000070100008586";
    const TODAY_STEPS_START: &str = "33daaddaad011000040009000008012400c1aa";
    const TODAY_TEMPERATURE_START: &str = "33daaddaad01100004000b00000a01000068ed";
    const TODAY_TEMPERATURE_STOP: &str = "33daaddaad01100004000c00010a0100007d5e";
    const TODAY_BLOOD_PRESSURE_START: &str = "33daaddaad01100004000d00000c010000d46b";
    const TODAY_RESPIRATION_START: &str = "33daaddaad01100004000f00000e0100005fe6";
    const TODAY_RESPIRATION_STOP: &str = "33daaddaad01100004001000010e0100009cf1";
    const TODAY_HRV_START: &str = "33daaddaad011000040011000010010000515a";
    const TODAY_HRV_STOP: &str = "33daaddaad0110000400120001100100008228";
    const EARLIER_HEART_RATE_START: &str = "33daaddaad011000040015000003000000dc2c";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex digits"))
            .collect()
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        let reply = |label, value: &str| (label, notified(&hex(value)));
        let health = |label, value: &str| {
            let event = Event::Notified {
                characteristic: AF2,
                value: hex(value),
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
            reply("challenge code", "04060c01102132435465768798a9bacb"),
            written.clone(),
            reply("answer accepted", "04050001"),
            written.clone(),
            reply("function table", "020200000040"),
            written.clone(),
            reply("extended function table", "02070004"),
            written.clone(),
            reply("clock acknowledged", "0301"),
            written.clone(),
            health("size", "33daaddaad011000050002000004000000edb8"),
            written.clone(),
            health("spo2 today 1", "33daaddaad012a0004000300000101030002000d"),
            reply("live data", "02a01027"),
            health("spo2 today 2", "33001100000000ea070b1d680100000104000000"),
            health("spo2 today 3", "3300601e618875"),
            written.clone(),
            health("spo2 stopped 1", "33daaddaad011900040004000101010000000000"),
            health("spo2 stopped 2", "3300000000000048c4"),
            written.clone(),
            health("stress today 1", "33daaddaad012e0004000500000201000004000d"),
            health("stress today 2", "33001500000000ea070b1d680100000208000000"),
            health("stress today 3", "3300230f000f650f6486e6"),
            written.clone(),
            health(
                "stress stopped 1",
                "33daaddaad011900040006000102010000000000",
            ),
            health("stress stopped 2", "33000000000000844b"),
            written.clone(),
            health("last night 1", "33daaddaad014700040007000007010000030028"),
            health("last night 2", "33002e000000000101ea070b1c171eea070b1d07"),
            health("last night 3", "3305c7011400fa0055006400030a020400520300"),
            health("last night 4", "330038600e00000000021e032d0105372e"),
            written.clone(),
            health(
                "sleep stopped 1",
                "33daaddaad011900040008000107010000000000",
            ),
            health("sleep stopped 2", "3300000000000074da"),
            written.clone(),
            health("steps today 1", "33daaddaad015100040009000008012400020024"),
            health("steps today 2", "3300380000000001ea070b1d00000f2b02000072"),
            health("steps today 3", "3306000090010000140000000200190000000000"),
            health("steps today 4", "330000000001a4010c12002c0109000187000406"),
            health("steps today 5", "33005a0009004296"),
            written.clone(),
            health(
                "steps stopped 1",
                "33daaddaad01190004000a000108010000000000",
            ),
            health("steps stopped 2", "330000000000004f5b"),
            written.clone(),
            health(
                "temperature today 1",
                "33daaddaad01420004000b00000a010000030020",
            ),
            health(
                "temperature today 2",
                "3300290000000001ea070b1d161e00683c010000",
            ),
            health(
                "temperature today 3",
                "3300420e7e0efbff000000000000000000000000",
            ),
            health("temperature today 4", "3300470e3c4c0eff000054db"),
            written.clone(),
            health(
                "temperature stopped 1",
                "33daaddaad01190004000c00010a010000000000",
            ),
            health("temperature stopped 2", "330000000000003211"),
            written.clone(),
            health(
                "blood pressure today 1",
                "33daaddaad013a0004000d00000c01000002001b",
            ),
            health(
                "blood pressure today 2",
                "33002100000000ea070b1da40100000000000000",
            ),
            health(
                "blood pressure today 3",
                "33060000000000000000000000000000794f1e76",
            ),
            health("blood pressure today 4", "334cad70"),
            written.clone(),
            health(
                "blood pressure stopped 1",
                "33daaddaad01190004000e00010c010000000000",
            ),
            health("blood pressure stopped 2", "3300000000000030de"),
            written.clone(),
            health(
                "respiration today 1",
                "33daaddaad01360004000f00000e01000003000e",
            ),
            health(
                "respiration today 2",
                "33001d00000000ea070b1d030000000000000000",
            ),
            health(
                "respiration today 3",
                "3300100e000010201c000003302a00003c7c20",
            ),
            written.clone(),
            health(
                "respiration stopped 1",
                "33daaddaad01190004001000010e010000000000",
            ),
            health("respiration stopped 2", "33000000000000c2a6"),
            written.clone(),
            health("hrv today 1", "33daaddaad013900040011000010010000050016"),
            health("hrv today 2", "33002000000000ea070b1d1c0200000a00000000"),
            health("hrv today 3", "330000000000000000000a2d050005c905c80501"),
            health("hrv today 4", "33800f"),
            written.clone(),
            health("hrv stopped 1", "33daaddaad011900040012000110010000000000"),
            health("hrv stopped 2", "330000000000002e74"),
            written.clone(),
            health(
                "heart rate today 1",
                "33daaddaad013c0004001300000301780003001d",
            ),
            health(
                "heart rate today 2",
                "33002300000000ea070b1d907e0000033a640a00",
            ),
            health(
                "heart rate today 3",
                "337814008c1e00a02800b42c01060000000048ff",
            ),
            health("heart rate today 4", "33002d4bd40f"),
            written.clone(),
            health(
                "heart rate more days 1",
                "33daaddaad011900040014000103010000000000",
            ),
            health("heart rate more days 2", "33000000000001a57d"),
            written.clone(),
            health(
                "heart rate earlier 1",
                "33daaddaad013a0004001500000300000002001d",
            ),
            health(
                "heart rate earlier 2",
                "33002100000000ea070b1c60350100033a640a00",
            ),
            health(
                "heart rate earlier 3",
                "337814008c1e00a02800b42c010400000000405a",
            ),
            health("heart rate earlier 4", "333d7086"),
            written.clone(),
            health(
                "heart rate stopped 1",
                "33daaddaad011900040016000103000000000000",
            ),
            health("heart rate stopped 2", "33000000000000982e"),
        ]
    }

    type Transcript = Vec<(&'static str, Progress)>;

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<(Transcript, IdoSession), String> {
        let mut session = IdoSession::new(resuming(SAVED_TODAY));
        let transcript = conversation_events()
            .into_iter()
            .map(|(label, event)| {
                session
                    .handle(event)
                    .map(|progress| (label, progress))
                    .map_err(|error| format!("{label}: {error}"))
            })
            .collect::<Result<_, _>>()?;
        Ok((transcript, session))
    }

    fn progress_after(label: &str) -> Option<Progress> {
        converse()
            .ok()?
            .0
            .into_iter()
            .find(|(event, _)| *event == label)
            .map(|(_, progress)| progress)
    }

    fn requests_after_event(label: &str) -> Option<Vec<Request>> {
        progress_after(label).map(|progress| progress.requests)
    }

    fn reading(at: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(at),
            end: UnixSeconds(at),
            measurement,
        }
    }

    fn steps(start: u32, end: u32, count: u32) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::StepCount(count),
        }
    }

    fn distance(start: u32, end: u32, meters: u32) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Distance { meters },
        }
    }

    fn energy(start: u32, end: u32, joules: u32) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::ActiveEnergy { joules },
        }
    }

    #[test]
    fn conversation_asks_for_the_pending_size_once_the_clock_is_set() {
        assert_eq!(
            requests_after_event("clock acknowledged"),
            Some(vec![write_request(&HEALTH_SIZE_REQUEST)])
        );
    }

    #[test]
    fn conversation_resumes_todays_spo2_from_its_saved_offset() {
        assert_eq!(
            requests_after_event("size"),
            Some(vec![write_request(&hex(TODAY_SPO2_START))])
        );
    }

    #[test]
    fn conversation_stops_spo2_once_its_record_arrived() {
        assert_eq!(
            requests_after_event("spo2 today 3"),
            Some(vec![write_request(&hex(TODAY_SPO2_STOP))])
        );
    }

    #[test]
    fn conversation_moves_on_to_stress_once_no_more_spo2_days_are_pending() {
        assert_eq!(
            requests_after_event("spo2 stopped 2"),
            Some(vec![write_request(&hex(TODAY_STRESS_START))])
        );
    }

    #[test]
    fn conversation_stops_stress_once_its_record_arrived() {
        assert_eq!(
            requests_after_event("stress today 3"),
            Some(vec![write_request(&hex(TODAY_STRESS_STOP))])
        );
    }

    #[test]
    fn conversation_moves_on_to_sleep_once_no_more_stress_days_are_pending() {
        assert_eq!(
            requests_after_event("stress stopped 2"),
            Some(vec![write_request(&hex(TODAY_SLEEP_START))])
        );
    }

    #[test]
    fn conversation_resumes_todays_steps_from_their_saved_offset() {
        assert_eq!(
            requests_after_event("sleep stopped 2"),
            Some(vec![write_request(&hex(TODAY_STEPS_START))])
        );
    }

    #[test]
    fn conversation_saves_where_each_record_of_today_ended() {
        assert_eq!(
            converse().map(|(_, session)| session.saved_state()),
            Ok(Some(SavedState(hex(
                "020201ea070b1d01050000000204000000037b00000008260000000a020000000c020000000e030000001005000000"
            ))))
        );
    }

    #[test]
    fn conversation_asks_for_temperature_once_the_steps_are_stopped() {
        assert_eq!(
            requests_after_event("steps stopped 2"),
            Some(vec![write_request(&hex(TODAY_TEMPERATURE_START))])
        );
    }

    #[test]
    fn conversation_stops_temperature_once_its_record_arrived() {
        assert_eq!(
            requests_after_event("temperature today 4"),
            Some(vec![write_request(&hex(TODAY_TEMPERATURE_STOP))])
        );
    }

    #[test]
    fn conversation_asks_for_blood_pressure_once_temperature_is_stopped() {
        assert_eq!(
            requests_after_event("temperature stopped 2"),
            Some(vec![write_request(&hex(TODAY_BLOOD_PRESSURE_START))])
        );
    }

    #[test]
    fn conversation_asks_for_respiration_once_blood_pressure_is_stopped() {
        assert_eq!(
            requests_after_event("blood pressure stopped 2"),
            Some(vec![write_request(&hex(TODAY_RESPIRATION_START))])
        );
    }

    #[test]
    fn conversation_stops_respiration_once_its_record_arrived() {
        assert_eq!(
            requests_after_event("respiration today 3"),
            Some(vec![write_request(&hex(TODAY_RESPIRATION_STOP))])
        );
    }

    #[test]
    fn conversation_asks_for_hrv_once_respiration_is_stopped() {
        assert_eq!(
            requests_after_event("respiration stopped 2"),
            Some(vec![write_request(&hex(TODAY_HRV_START))])
        );
    }

    #[test]
    fn conversation_stops_hrv_once_its_record_arrived() {
        assert_eq!(
            requests_after_event("hrv today 4"),
            Some(vec![write_request(&hex(TODAY_HRV_STOP))])
        );
    }

    #[test]
    fn conversation_asks_for_the_earlier_heart_rate_day_the_watch_has_pending() {
        assert_eq!(
            requests_after_event("heart rate more days 2"),
            Some(vec![write_request(&hex(EARLIER_HEART_RATE_START))])
        );
    }

    #[test]
    fn conversation_ignores_frames_no_step_waits_for() {
        let ignored = ["live data", "spo2 today 1", "steps today 4", "written"];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_finishes_after_the_last_heart_rate_day() {
        assert_eq!(
            progress_after("heart rate stopped 2")
                .map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn conversation_turns_every_synced_record_into_samples() {
        let samples = converse().map(|(transcript, _)| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let spo2 = |at, percent| reading(at, Measurement::OxygenSaturation { percent });
        let sleep = |start, end, stage| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        };
        let stress = |at, score| reading(at, Measurement::Stress { score });
        let heart_rate = |at, bpm| reading(at, Measurement::HeartRate { bpm });
        let resting = |start, end| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::RestingHeartRate { bpm: 58 },
        };
        let blood_pressure = |at, systolic_mmhg, diastolic_mmhg| {
            let measurement = Measurement::BloodPressure {
                systolic_mmhg,
                diastolic_mmhg,
            };
            reading(at, measurement)
        };

        let skin_temperature =
            |at, deci_celsius| reading(at, Measurement::SkinTemperature { deci_celsius });
        let respiratory_rate = |at, breaths_per_minute| {
            reading(at, Measurement::RespiratoryRate { breaths_per_minute })
        };

        let hrv =
            |at, milliseconds| reading(at, Measurement::HeartRateVariability { milliseconds });

        assert_eq!(
            samples,
            Ok(vec![
                spo2(1_795_912_200, 96),
                spo2(1_795_914_000, 97),
                stress(1_795_912_200, 35),
                stress(1_795_914_900, 100),
                sleep(1_795_888_800, 1_795_890_600, SleepStage::Light),
                sleep(1_795_890_600, 1_795_893_300, SleepStage::Deep),
                sleep(1_795_893_300, 1_795_893_600, SleepStage::Awake),
                steps(1_795_923_000, 1_795_923_900, 420),
                steps(1_795_923_900, 1_795_924_800, 135),
                distance(1_795_923_000, 1_795_923_900, 300),
                distance(1_795_923_900, 1_795_924_800, 90),
                energy(1_795_923_000, 1_795_923_900, 75_312),
                energy(1_795_923_900, 1_795_924_800, 25_104),
                skin_temperature(1_795_971_600, 3655),
                skin_temperature(1_795_971_660, 3660),
                blood_pressure(1_795_915_800, 121, 79),
                blood_pressure(1_795_917_600, 118, 76),
                respiratory_rate(1_795_894_200, 16),
                respiratory_rate(1_795_901_400, 60),
                hrv(1_795_923_600, 45),
                hrv(1_795_924_500, 200),
                hrv(1_795_924_800, 1),
                heart_rate(1_795_923_000, 72),
                heart_rate(1_795_923_300, 75),
                resting(1_795_890_600, 1_795_977_000),
                heart_rate(1_795_883_400, 64),
                heart_rate(1_795_883_490, 61),
                resting(1_795_804_200, 1_795_890_600),
            ])
        );
    }
}
