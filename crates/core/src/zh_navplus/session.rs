use super::Error;
use super::commands::{
    BindAnswer, MEASURE_KEY, bind_inquiry_command, bind_request_command, measure_start_command,
    measure_stop_command, set_time_command, set_time_zone_command,
};
use super::frame::{ChecksumMode, FrameAssembler, decode_frame};
use super::link::{Link, Pacing};
use super::report::{Report, decode_report};
use super::sync::report_samples;
use super::wear_link::{PROTOBUF_CONTROL, PROTOBUF_REPLIES, SPORT_RECORDS, WearChannel};
use super::workouts::{Taken, WorkoutSync};
use crate::readings::{Measurement, Sample};
use crate::session::{
    Characteristic, Clock, Event, LiveMeasurement, LiveSettings, Progress, Request, SavedState,
    Session, SessionError, UnsupportedMeasurement, Uuid,
};
use crate::time::{LocalDateTime, UtcOffset};

const BIG_DATA_SERVICE: Uuid = Uuid::short(0x2001);
const LEGACY_REPLIES: Uuid = Uuid::short(0x0003);
const BIG_DATA_REPLIES: Uuid = Uuid::short(0x2003);
const UPLOAD_CONTROL: Uuid = Uuid(0x1618_6F04_0000_1000_8000_0080_7F9B_34FB);
const SUBSCRIPTION_ORDER: [Uuid; 6] = [
    LEGACY_REPLIES,
    BIG_DATA_REPLIES,
    PROTOBUF_REPLIES,
    PROTOBUF_CONTROL,
    SPORT_RECORDS,
    UPLOAD_CONTROL,
];
const LEGACY_CHANNEL: Channel = Channel {
    commands: 0x0002,
    replies: 0x0003,
    pacing: Pacing::Timed,
};
const BIG_DATA_CHANNEL: Channel = Channel {
    commands: 0x2002,
    replies: 0x2003,
    pacing: Pacing::DeviceAnswers,
};
/// The vendor asks for the checksum mode only after the upload, so it checks the reports with CRC-8.
const UPLOAD_CHECKSUM: ChecksumMode = ChecksumMode::Crc8;
const SAVED_STATE_VERSION: u8 = 1;

/// Whether this phone has bound the watch before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    /// The wearer accepts the bind on the watch, so the app's timeout must leave them time.
    First,
    /// The session asks whether the watch is still bound.
    Reconnect,
}

impl Pairing {
    /// A saved state means this phone bound the watch before.
    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        match state.0.as_slice() {
            [SAVED_STATE_VERSION] => Ok(Pairing::Reconnect),
            _ => Err(Error::InvalidSavedState),
        }
    }

    fn bind_command(self) -> Vec<u8> {
        match self {
            Pairing::First => bind_request_command(),
            Pairing::Reconnect => bind_inquiry_command(),
        }
    }
}

/// What the phone knows before it connects; the watch keeps no history depth to ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, sent as the time zone and used to place the reports.
    pub offset: UtcOffset,
    pub pairing: Pairing,
}

/// One ZH NavPlus sync: bind, set the clock, take the reports the watch pushes, then its stored workouts.
/// A live session sets the clock, then measures the heart rate on demand instead.
pub struct ZhNavPlusSession {
    config: SessionConfig,
    live_clock: Option<Clock>,
    replies: FrameAssembler,
    step: Step,
    bound: bool,
    workouts: Option<WearChannel>,
}

enum Step {
    AwaitingServices,
    Binding(Link),
    Syncing(Link),
    /// Waits for the heart rate the watch measures on demand; the clock dates it.
    Measuring(Link, Clock),
    /// Waits for the watch to answer the stop.
    Closing(Link),
    TakingWorkouts(Box<WorkoutSync>),
    Finished,
}

impl Step {
    fn hears(&self, characteristic: Characteristic) -> bool {
        match self {
            Step::Binding(link)
            | Step::Syncing(link)
            | Step::Measuring(link, _)
            | Step::Closing(link) => link.hears(characteristic),
            Step::AwaitingServices | Step::TakingWorkouts(_) | Step::Finished => false,
        }
    }
}

/// The AB characteristics: 2002 and 2003 when the big-data service 2001 exists, else 0002 and 0003.
struct Channel {
    commands: u16,
    replies: u16,
    pacing: Pacing,
}

type Advance = Result<(Step, Progress), SessionError>;

impl ZhNavPlusSession {
    pub fn new(config: SessionConfig) -> Self {
        ZhNavPlusSession {
            config,
            live_clock: None,
            replies: FrameAssembler::default(),
            step: Step::AwaitingServices,
            bound: false,
            workouts: None,
        }
    }

    /// Measures the heart rate on demand: the watch answers once and the session ends.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        match live.measurement {
            LiveMeasurement::HeartRate => Ok(ZhNavPlusSession {
                live_clock: Some(live.clock),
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
            (
                Step::TakingWorkouts(mut sync),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if sync.hears(characteristic) => {
                let taken = sync.take(characteristic, &value)?;
                Ok(continue_workouts(sync, taken))
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if step.hears(characteristic) => self.join_chunk(step, &value),
            (step, _) => unchanged(step),
        }
    }

    fn connect(&mut self, characteristics: &[Characteristic]) -> Advance {
        let link = open_link(characteristics)?;
        self.workouts = WearChannel::find(characteristics);
        let subscriptions = SUBSCRIPTION_ORDER
            .iter()
            .filter_map(|uuid| find(characteristics, *uuid))
            .map(Request::Subscribe);
        let requests = subscriptions
            .chain(link.send(&self.config.pairing.bind_command()))
            .collect();
        Ok((Step::Binding(link), requesting(requests)))
    }

    /// A chunk that does not complete a frame, or cannot start one, is nothing a step waits for.
    fn join_chunk(&mut self, step: Step, chunk: &[u8]) -> Advance {
        match self.replies.push(chunk) {
            Ok(Some(frame)) => self.take_frame(step, &frame),
            Ok(None) | Err(_) => unchanged(step),
        }
    }

    /// Reports the codec does not know, and those the vendor discards for their invalid date, are skipped.
    fn take_frame(&mut self, step: Step, bytes: &[u8]) -> Advance {
        let frame = decode_frame(bytes, UPLOAD_CHECKSUM)?;
        match decode_report(&frame) {
            Ok(report) => self.take_report(step, report),
            Err(Error::UnsupportedReport { .. } | Error::InvalidDate { .. }) => unchanged(step),
            Err(error) => Err(error.into()),
        }
    }

    fn take_report(&mut self, step: Step, report: Report) -> Advance {
        match (step, report) {
            (Step::Binding(link), Report::Bind(answer)) => self.bound(link, answer),
            (Step::Syncing(_), Report::SyncComplete) => self.take_workouts(),
            (Step::Syncing(link), report) => take_upload(link, report, self.config.offset),
            (Step::Measuring(link, clock), report) => take_measurement(link, clock, report),
            (Step::Closing(_), Report::DeviceAnswer(answer))
                if answer.answered_key == MEASURE_KEY =>
            {
                Ok((Step::Finished, finished()))
            }
            (step, _) => unchanged(step),
        }
    }

    fn bound(&mut self, link: Link, answer: BindAnswer) -> Advance {
        match answer {
            BindAnswer::Accepted | BindAnswer::Bound => {
                self.bound = true;
                self.set_clock(link)
            }
            BindAnswer::Refused => Err(Error::BindRefused.into()),
            BindAnswer::NotBound => Err(Error::NotBound.into()),
        }
    }

    /// The workouts follow the daily reports; a watch without the protobuf service has none.
    fn take_workouts(&self) -> Advance {
        let Some(channel) = self.workouts else {
            return Ok((Step::Finished, finished()));
        };
        let (sync, taken) = WorkoutSync::start(channel)?;
        Ok(continue_workouts(Box::new(sync), taken))
    }

    /// set_time is all the vendor app sends before the watch pushes its stored reports.
    fn set_clock(&self, mut link: Link) -> Advance {
        let mut frames = vec![
            set_time_command(self.config.now)?,
            set_time_zone_command(self.config.offset)?,
        ];
        let Some(clock) = self.live_clock else {
            let requests = link.send_in_turn(frames);
            return Ok((Step::Syncing(link), requesting(requests)));
        };
        frames.push(measure_start_command());
        let requests = link.send_in_turn(frames);
        Ok((Step::Measuring(link, clock), requesting(requests)))
    }
}

impl Session for ZhNavPlusSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    fn saved_state(&self) -> Option<SavedState> {
        self.bound.then(|| SavedState(vec![SAVED_STATE_VERSION]))
    }

    /// A measurement closes once the watch answers the stop; anything else ends at once.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Measuring(mut link, _) = std::mem::replace(&mut self.step, Step::Finished) else {
            return Ok(finished());
        };
        let requests = link.send_in_turn(vec![measure_stop_command()]);
        self.step = Step::Closing(link);
        Ok(requesting(requests))
    }
}

fn take_upload(mut link: Link, report: Report, offset: UtcOffset) -> Advance {
    match report {
        Report::DeviceAnswer(_) => {
            let requests = link.answered();
            Ok((Step::Syncing(link), requesting(requests)))
        }
        report => {
            let progress = Progress {
                samples: report_samples(&report, offset)?,
                ..Progress::default()
            };
            Ok((Step::Syncing(link), progress))
        }
    }
}

/// A zero is no reading: the facts state no range for the on-demand heart rate. The first reading is the result,
/// so the session stops the measurement and ends once the watch answers.
fn take_measurement(mut link: Link, clock: Clock, report: Report) -> Advance {
    match report {
        Report::DeviceAnswer(_) => {
            let requests = link.answered();
            Ok((Step::Measuring(link, clock), requesting(requests)))
        }
        Report::OneKeyHeartRate { bpm } if bpm != 0 => {
            let now = clock();
            let requests = link.send_in_turn(vec![measure_stop_command()]);
            let progress = Progress {
                requests,
                samples: vec![Sample {
                    start: now,
                    end: now,
                    measurement: Measurement::HeartRate { bpm },
                }],
                ..Progress::default()
            };
            Ok((Step::Closing(link), progress))
        }
        _ => Ok((Step::Measuring(link, clock), Progress::default())),
    }
}

fn continue_workouts(sync: Box<WorkoutSync>, taken: Taken) -> (Step, Progress) {
    let step = if taken.finished {
        Step::Finished
    } else {
        Step::TakingWorkouts(sync)
    };
    let progress = Progress {
        requests: taken.requests,
        samples: taken.samples,
        finished: taken.finished,
        ..Progress::default()
    };
    (step, progress)
}

fn open_link(characteristics: &[Characteristic]) -> Result<Link, Error> {
    let has_big_data = characteristics
        .iter()
        .any(|characteristic| characteristic.service == BIG_DATA_SERVICE);
    let channel = if has_big_data {
        BIG_DATA_CHANNEL
    } else {
        LEGACY_CHANNEL
    };
    Ok(Link::new(
        require(characteristics, channel.commands)?,
        require(characteristics, channel.replies)?,
        channel.pacing,
    ))
}

fn find(characteristics: &[Characteristic], uuid: Uuid) -> Option<Characteristic> {
    characteristics
        .iter()
        .copied()
        .find(|characteristic| characteristic.uuid == uuid)
}

fn require(characteristics: &[Characteristic], short_uuid: u16) -> Result<Characteristic, Error> {
    find(characteristics, Uuid::short(short_uuid))
        .ok_or(Error::MissingCharacteristic { uuid: short_uuid })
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
    use crate::time::UnixSeconds;

    const LEGACY_SERVICE: Uuid = Uuid::short(0x0001);
    const PROTOBUF_SERVICE: Uuid = Uuid(0x1618_6F00_0000_1000_8000_0080_7F9B_34FB);
    const C0002: Characteristic = characteristic(LEGACY_SERVICE, Uuid::short(0x0002));
    const C0003: Characteristic = characteristic(LEGACY_SERVICE, Uuid::short(0x0003));
    const C2002: Characteristic = characteristic(BIG_DATA_SERVICE, Uuid::short(0x2002));
    const C2003: Characteristic = characteristic(BIG_DATA_SERVICE, Uuid::short(0x2003));
    const C6F01: Characteristic = characteristic(PROTOBUF_SERVICE, PROTOBUF_REPLIES);
    const C6F02: Characteristic = characteristic(PROTOBUF_SERVICE, PROTOBUF_CONTROL);
    const C6F03: Characteristic = characteristic(PROTOBUF_SERVICE, SPORT_RECORDS);
    const C6F04: Characteristic = characteristic(PROTOBUF_SERVICE, UPLOAD_CONTROL);
    const BIND_REQUEST: [u8; 14] = [
        0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x6C, 0x00, 0x01, 0x00,
    ];
    const BIND_INQUIRY: [u8; 14] = [
        0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x6C, 0x00, 0x01, 0x01,
    ];
    const SET_TIME: [u8; 17] = [
        0xAB, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x04, 0x6A, 0xFA,
        0xA0, 0x00,
    ];
    const SET_TIME_ZONE: [u8; 14] = [
        0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x69, 0x00, 0x01, 0x16,
    ];
    const BIND_ACCEPTED: [u8; 15] = [
        0xAB, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x34, 0x00, 0x02, 0x00, 0x01,
    ];
    const DEVICE_ANSWER: [u8; 15] = [
        0xAB, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0xAC, 0x00, 0x02, 0x01, 0x00,
    ];
    const SYNC_COMPLETE: [u8; 13] = [
        0xAB, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00,
    ];
    const FIRST_PAIRING: SessionConfig = SessionConfig {
        now: LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 10,
            minute: 0,
            second: 0,
        },
        offset: UtcOffset { minutes: 330 },
        pairing: Pairing::First,
    };

    const fn characteristic(service: Uuid, uuid: Uuid) -> Characteristic {
        Characteristic { service, uuid }
    }

    fn write(characteristic: Characteristic, value: &[u8]) -> Request {
        Request::Write {
            characteristic,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn interval() -> Request {
        Request::Pause { milliseconds: 20 }
    }

    fn notified(characteristic: Characteristic, value: &[u8]) -> Event {
        Event::Notified {
            characteristic,
            value: value.to_vec(),
        }
    }

    fn connected(config: SessionConfig, characteristics: Vec<Characteristic>) -> ZhNavPlusSession {
        let mut session = ZhNavPlusSession::new(config);
        let _ = session.handle(Event::Connected { characteristics });
        session
    }

    fn legacy_watch(config: SessionConfig) -> ZhNavPlusSession {
        connected(config, vec![C0002, C0003])
    }

    fn big_data_watch() -> ZhNavPlusSession {
        connected(FIRST_PAIRING, vec![C0002, C0003, C2002, C2003])
    }

    fn requests(progress: Result<Progress, SessionError>) -> Option<Vec<Request>> {
        progress.ok().map(|progress| progress.requests)
    }

    fn error(result: Result<Progress, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    fn with_value(frame: &[u8], value: &[u8]) -> Vec<u8> {
        frame[..13].iter().chain(value).copied().collect()
    }

    #[test]
    fn rejects_a_watch_without_the_0002_command_characteristic() {
        let mut session = ZhNavPlusSession::new(FIRST_PAIRING);
        let result = session.handle(Event::Connected {
            characteristics: vec![C0003],
        });

        assert_eq!(
            error(result),
            Some(Error::MissingCharacteristic { uuid: 0x0002 })
        );
    }

    #[test]
    fn requires_2003_once_the_big_data_service_exists() {
        let mut session = ZhNavPlusSession::new(FIRST_PAIRING);
        let result = session.handle(Event::Connected {
            characteristics: vec![C0002, C0003, C2002],
        });

        assert_eq!(
            error(result),
            Some(Error::MissingCharacteristic { uuid: 0x2003 })
        );
    }

    #[test]
    fn subscribes_in_the_vendor_order_then_asks_the_wearer_to_bind() {
        let mut session = ZhNavPlusSession::new(FIRST_PAIRING);
        let progress = session.handle(Event::Connected {
            characteristics: vec![C6F04, C6F03, C6F02, C6F01, C2003, C2002, C0003, C0002],
        });

        assert_eq!(
            requests(progress),
            Some(vec![
                Request::Subscribe(C0003),
                Request::Subscribe(C2003),
                Request::Subscribe(C6F01),
                Request::Subscribe(C6F02),
                Request::Subscribe(C6F03),
                Request::Subscribe(C6F04),
                write(C2002, &BIND_REQUEST),
                interval(),
            ])
        );
    }

    #[test]
    fn asks_whether_the_watch_is_still_bound_on_reconnect() {
        let mut session = ZhNavPlusSession::new(SessionConfig {
            pairing: Pairing::Reconnect,
            ..FIRST_PAIRING
        });
        let progress = session.handle(Event::Connected {
            characteristics: vec![C0002, C0003],
        });

        assert_eq!(
            requests(progress),
            Some(vec![
                Request::Subscribe(C0003),
                write(C0002, &BIND_INQUIRY),
                interval()
            ])
        );
    }

    #[test]
    fn sets_the_clock_once_the_watch_says_it_is_still_bound() {
        let mut session = legacy_watch(FIRST_PAIRING);
        let still_bound = with_value(&BIND_ACCEPTED, &[0x01, 0x01]);
        let progress = session.handle(notified(C0003, &still_bound));

        assert_eq!(
            requests(progress).and_then(|requests| requests.first().cloned()),
            Some(write(C0002, &SET_TIME))
        );
    }

    #[test]
    fn saves_the_bind_once_the_watch_confirms_it() {
        let mut session = legacy_watch(FIRST_PAIRING);
        let still_bound = with_value(&BIND_ACCEPTED, &[0x01, 0x01]);
        let _ = session.handle(notified(C0003, &still_bound));

        assert_eq!(session.saved_state(), Some(SavedState(vec![0x01])));
    }

    #[test]
    fn keeps_no_state_before_the_watch_answers_the_bind() {
        let session = legacy_watch(FIRST_PAIRING);

        assert_eq!(session.saved_state(), None);
    }

    #[test]
    fn reconnects_when_a_bind_was_saved() {
        assert_eq!(
            Pairing::from_saved_state(&SavedState(vec![0x01])),
            Ok(Pairing::Reconnect)
        );
    }

    #[test]
    fn rejects_a_saved_bind_of_another_version() {
        assert_eq!(
            Pairing::from_saved_state(&SavedState(vec![0x02])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn fails_when_the_wearer_refuses_the_bind() {
        let mut session = legacy_watch(FIRST_PAIRING);
        let refused = with_value(&BIND_ACCEPTED, &[0x00, 0x00]);

        assert_eq!(
            error(session.handle(notified(C0003, &refused))),
            Some(Error::BindRefused)
        );
    }

    #[test]
    fn fails_when_the_watch_is_no_longer_bound() {
        let mut session = legacy_watch(FIRST_PAIRING);
        let not_bound = with_value(&BIND_ACCEPTED, &[0x01, 0x00]);

        assert_eq!(
            error(session.handle(notified(C0003, &not_bound))),
            Some(Error::NotBound)
        );
    }

    #[test]
    fn fails_on_a_bind_answer_too_short_to_read() {
        let mut session = legacy_watch(FIRST_PAIRING);
        let mut short = with_value(&BIND_ACCEPTED, &[0x00]);
        short[3] = 0x06;
        short[12] = 0x01;

        assert_eq!(
            error(session.handle(notified(C0003, &short))),
            Some(Error::ValueTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn ignores_frames_no_step_waits_for() {
        let mut session = legacy_watch(FIRST_PAIRING);
        let ignored = [
            notified(C0003, &[0x01, 0x02]),
            notified(C0003, &DEVICE_ANSWER),
            notified(C0003, &SYNC_COMPLETE),
            notified(C6F01, &BIND_ACCEPTED),
            Event::Written(C0002),
        ];

        assert_eq!(
            ignored
                .into_iter()
                .map(|event| session.handle(event).ok())
                .collect::<Vec<_>>(),
            vec![Some(Progress::default()); 5]
        );
    }

    #[test]
    fn holds_the_time_zone_for_a_device_answer_on_2002() {
        let mut session = big_data_watch();

        assert_eq!(
            requests(session.handle(notified(C2003, &BIND_ACCEPTED))),
            Some(vec![write(C2002, &SET_TIME), interval()])
        );
    }

    #[test]
    fn writes_the_time_zone_once_the_watch_answers_set_time_on_2002() {
        let mut session = big_data_watch();
        let _ = session.handle(notified(C2003, &BIND_ACCEPTED));

        assert_eq!(
            requests(session.handle(notified(C2003, &DEVICE_ANSWER))),
            Some(vec![write(C2002, &SET_TIME_ZONE), interval()])
        );
    }

    #[test]
    fn rejects_a_report_whose_checksum_fails() {
        let mut session = legacy_watch(FIRST_PAIRING);
        let _ = session.handle(notified(C0003, &BIND_ACCEPTED));
        let steps = [
            0xAB, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x02, 0x00, 0x04, 0x35,
            0x7C, 0x00, 0x00,
        ];

        assert!(matches!(
            error(session.handle(notified(C0003, &steps))),
            Some(Error::ChecksumMismatch { .. })
        ));
    }

    const STEPS: [u8; 23] = [
        0xAB, 0x00, 0x00, 0x0F, 0x53, 0x00, 0x00, 0x00, 0x03, 0x00, 0x02, 0x00, 0x0A, 0x35, 0x7C,
        0x00, 0x03, 0x00, 0x64, 0x00, 0x00, 0x00, 0xFA,
    ];
    const SLEEP: [u8; 22] = [
        0xAB, 0x00, 0x00, 0x0E, 0x28, 0x00, 0x00, 0x00, 0x03, 0x00, 0x03, 0x00, 0x09, 0x35, 0x7C,
        0x03, 0xBB, 0xC2, 0x11, 0xE3, 0x35, 0xA4,
    ];
    const HEART_RATE_HEADER: [u8; 17] = [
        0xAB, 0x00, 0x01, 0x29, 0x58, 0x00, 0x00, 0x00, 0x03, 0x00, 0x0D, 0x01, 0x24, 0x35, 0x7C,
        0x00, 0x00,
    ];
    const SPO2: [u8; 21] = [
        0xAB, 0x00, 0x00, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x27, 0x00, 0x08, 0x00, 0x00,
        0x01, 0x6A, 0xFA, 0x80, 0x00, 0x61,
    ];
    const TEMPERATURE: [u8; 21] = [
        0xAB, 0x00, 0x00, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x28, 0x00, 0x08, 0x00, 0x00,
        0x01, 0x6A, 0xFA, 0x80, 0x00, 0x42,
    ];
    const STRESS: [u8; 21] = [
        0xAB, 0x00, 0x00, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x38, 0x00, 0x08, 0x00, 0x00,
        0x01, 0x6A, 0xFA, 0x80, 0x00, 0x28,
    ];
    const BLOOD_PRESSURE: [u8; 23] = [
        0xAB, 0x00, 0x00, 0x0F, 0xE6, 0x00, 0x00, 0x00, 0x03, 0x00, 0x10, 0x00, 0x0A, 0x00, 0x00,
        0x01, 0x6A, 0xFA, 0x80, 0x00, 0x46, 0x78, 0x50,
    ];
    const STEPS_ON_THE_INVALID_DATE: [u8; 17] = [
        0xAB, 0x00, 0x00, 0x09, 0x89, 0x00, 0x00, 0x00, 0x03, 0x00, 0x02, 0x00, 0x04, 0x20, 0x21,
        0x00, 0x00,
    ];
    const ACTIVITY_DURATION: [u8; 18] = [
        0xAB, 0x00, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x37, 0x00, 0x05, 0x35, 0x7C,
        0x00, 0x01, 0x05,
    ];
    const NOTIFICATION_LENGTH: usize = 20;
    const RECORD_INSTANT: u32 = 1_795_919_400;
    const WATCH_READY: [u8; 6] = [0x00, 0x00, 0x01, 0x01, 0x00, 0x00];
    const WATCH_CONFIRM: [u8; 6] = [0x00, 0x00, 0x01, 0x00, 0x00, 0x00];
    const ONE_PACKET_HEADER: [u8; 6] = [0x00, 0x00, 0x00, 0x00, 0x01, 0x00];
    const TWO_PACKET_HEADER: [u8; 6] = [0x00, 0x00, 0x00, 0x00, 0x02, 0x00];
    const PACKET_DATA_LENGTH: usize = 18;
    const RUN_STARTED_AT: u32 = 1_794_727_424;
    const RIDE_STARTED_AT: u32 = 1_794_800_000;
    const HISTORY_IDS_COMMAND: &str = "080810025200";
    const HISTORY_IDS_REPLY: &str =
        "08081002521e121c005ef96a160084005ef96a160085e0f2f86a1660a1406cf76a160005";
    const RUN_REQUEST: &str = "080810035210120e005ef96a160084005ef96a160085";
    const RUN_CONFIRM: &str = "0808100552101a0e005ef96a160084005ef96a160085";
    const RUN_POINTS: &str = "005ef96a160084000000000000000000000000";
    const RUN_REPORT: &str =
        "005ef96a1600850000000000005ef96a0865f96a080700008813000038010000000000000000";
    const TODAY_IDS_COMMAND: &str = "080810015200";
    const TODAY_IDS_REPLY: &str = "08081001520912078079fa6a160099";
    const RIDE_REQUEST: &str = "08081003520912078079fa6a160099";
    const RIDE_CONFIRM: &str = "0808100552091a078079fa6a160099";
    const RIDE_REPORT: &str =
        "8079fa6a16009900000000008079fa6a9087fa6a100e000008520000bc020000000000000000";

    fn heart_rate_day() -> Vec<u8> {
        let mut slots = [0; 288];
        slots[120] = 72;
        slots[121] = 75;
        HEART_RATE_HEADER.iter().chain(&slots).copied().collect()
    }

    /// The watch notifies a frame in 20-byte pieces, each labelled for the transcript.
    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .filter_map(|start| u8::from_str_radix(&hex[start..start + 2], 16).ok())
            .collect()
    }

    fn indexed(index: u8, data: &[u8]) -> Vec<u8> {
        [&[index, 0x00], data].concat()
    }

    fn packets(data: &[u8]) -> Vec<Vec<u8>> {
        (1..)
            .zip(data.chunks(PACKET_DATA_LENGTH))
            .map(|(index, chunk)| indexed(index, chunk))
            .collect()
    }

    /// The writes of a one-packet record transfer: part `part` of `parts`, then the record's bytes.
    fn record_transfer(parts: u8, part: u8, record: &[u8]) -> Vec<u8> {
        indexed(1, &[&[parts, 0x00, part, 0x00], record].concat())
    }

    /// A command the phone sends: header, the watch's ready, the packets, the watch's confirmation.
    fn command_exchange(label: &str) -> Vec<(String, Event)> {
        vec![
            (format!("{label} ready"), notified(C6F02, &WATCH_READY)),
            (format!("{label} accepted"), notified(C6F02, &WATCH_CONFIRM)),
        ]
    }

    fn reply_on_6f01(label: &str, reply: &[u8]) -> Vec<(String, Event)> {
        let header = (
            format!("{label} header"),
            notified(
                C6F01,
                &[
                    0x00,
                    0x00,
                    0x00,
                    0x00,
                    reply.chunks(PACKET_DATA_LENGTH).count() as u8,
                    0x00,
                ],
            ),
        );
        let packets = packets(reply)
            .into_iter()
            .enumerate()
            .map(|(number, packet)| {
                (
                    format!("{label} packet {}", number + 1),
                    notified(C6F01, &packet),
                )
            });
        std::iter::once(header).chain(packets).collect()
    }

    fn record_on_6f03(label: &str, parts: u8, part: u8, record: &[u8]) -> Vec<(String, Event)> {
        vec![
            (
                format!("{label} header"),
                notified(C6F03, &ONE_PACKET_HEADER),
            ),
            (
                label.to_owned(),
                notified(C6F03, &record_transfer(parts, part, record)),
            ),
        ]
    }

    fn pushed(label: &str, frame: &[u8]) -> Vec<(String, Event)> {
        frame
            .chunks(NOTIFICATION_LENGTH)
            .map(|chunk| (label.to_owned(), notified(C0003, chunk)))
            .collect()
    }

    fn conversation_events() -> Vec<(String, Event)> {
        let event = |label: &str, event| vec![(label.to_owned(), event)];
        [
            event(
                "connected",
                Event::Connected {
                    characteristics: vec![C0002, C0003, C6F01, C6F02, C6F03],
                },
            ),
            event("subscribed", Event::Subscribed(C0003)),
            event("subscribed", Event::Subscribed(C6F01)),
            event("subscribed", Event::Subscribed(C6F02)),
            event("subscribed", Event::Subscribed(C6F03)),
            event("written", Event::Written(C0002)),
            event(
                "protobuf chatter",
                notified(C6F01, &[0x00, 0x00, 0x00, 0x00, 0x01, 0x00]),
            ),
            pushed("bind accepted", &BIND_ACCEPTED),
            event("written", Event::Written(C0002)),
            event("written", Event::Written(C0002)),
            pushed("device answer", &DEVICE_ANSWER),
            pushed("steps", &STEPS),
            pushed("sleep", &SLEEP),
            pushed("heart rate", &heart_rate_day()),
            pushed("spo2", &SPO2),
            pushed("temperature", &TEMPERATURE),
            pushed("stress", &STRESS),
            pushed("blood pressure", &BLOOD_PRESSURE),
            pushed("invalid date", &STEPS_ON_THE_INVALID_DATE),
            pushed("activity duration", &ACTIVITY_DURATION),
            pushed("sync complete", &SYNC_COMPLETE),
            command_exchange("history ids"),
            reply_on_6f01("history ids", &bytes(HISTORY_IDS_REPLY)),
            command_exchange("run request"),
            record_on_6f03("run points", 1, 1, &bytes(RUN_POINTS)),
            record_on_6f03("run report part 1", 2, 1, &bytes(RUN_REPORT)[..20]),
            record_on_6f03("run report part 2", 2, 2, &bytes(RUN_REPORT)[20..]),
            command_exchange("run confirm"),
            command_exchange("today ids"),
            reply_on_6f01("today ids", &bytes(TODAY_IDS_REPLY)),
            command_exchange("ride request"),
            record_on_6f03("ride report", 1, 1, &bytes(RIDE_REPORT)),
            command_exchange("ride confirm"),
        ]
        .concat()
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(String, Progress)>, String> {
        let mut session = ZhNavPlusSession::new(FIRST_PAIRING);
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

    fn progress_after(label: &str) -> Option<Progress> {
        converse()
            .ok()?
            .into_iter()
            .find(|(event, _)| event == label)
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
    fn conversation_subscribes_to_what_the_watch_has_then_asks_the_wearer_to_bind() {
        assert_eq!(
            progress_after("connected").map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(C0003),
                Request::Subscribe(C6F01),
                Request::Subscribe(C6F02),
                Request::Subscribe(C6F03),
                write(C0002, &BIND_REQUEST),
                interval(),
            ])
        );
    }

    #[test]
    fn conversation_sets_the_time_and_time_zone_once_the_wearer_accepts() {
        assert_eq!(
            progress_after("bind accepted").map(|progress| progress.requests),
            Some(vec![
                write(C0002, &SET_TIME),
                interval(),
                write(C0002, &SET_TIME_ZONE),
                interval(),
            ])
        );
    }

    #[test]
    fn conversation_ignores_what_the_sync_does_not_use() {
        let ignored = [
            "protobuf chatter",
            "device answer",
            "invalid date",
            "activity duration",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    fn requests_after(label: &str) -> Option<Vec<Request>> {
        progress_after(label).map(|progress| progress.requests)
    }

    fn command_packets(command: &str) -> Vec<Request> {
        packets(&bytes(command))
            .iter()
            .map(|packet| write(C6F02, packet))
            .collect()
    }

    #[test]
    fn conversation_asks_for_the_earlier_workouts_when_the_daily_upload_ends() {
        assert_eq!(
            progress_after("sync complete").map(|progress| (progress.requests, progress.finished)),
            Some((vec![write(C6F02, &ONE_PACKET_HEADER)], false))
        );
    }

    #[test]
    fn conversation_writes_the_history_command_once_the_watch_is_ready() {
        assert_eq!(
            requests_after("history ids ready"),
            Some(command_packets(HISTORY_IDS_COMMAND))
        );
    }

    #[test]
    fn conversation_accepts_the_id_reply_on_6f01() {
        assert_eq!(
            requests_after("history ids header"),
            Some(vec![write(C6F01, &WATCH_READY)])
        );
    }

    #[test]
    fn conversation_requests_the_run_once_its_ids_are_in_and_skips_the_rest() {
        assert_eq!(
            requests_after("history ids packet 2"),
            Some(vec![
                write(C6F01, &WATCH_CONFIRM),
                write(C6F02, &TWO_PACKET_HEADER)
            ])
        );
    }

    #[test]
    fn conversation_writes_the_request_for_both_run_records() {
        assert_eq!(
            requests_after("run request ready"),
            Some(command_packets(RUN_REQUEST))
        );
    }

    #[test]
    fn conversation_confirms_each_record_transfer_on_6f03() {
        let confirm = Some(vec![write(C6F03, &WATCH_CONFIRM)]);

        assert_eq!(
            ["run points", "run report part 1"].map(requests_after),
            [confirm.clone(), confirm]
        );
    }

    #[test]
    fn conversation_confirms_the_run_only_after_its_report_is_read() {
        assert_eq!(
            requests_after("run report part 2"),
            Some(vec![
                write(C6F03, &WATCH_CONFIRM),
                write(C6F02, &TWO_PACKET_HEADER)
            ])
        );
    }

    #[test]
    fn conversation_confirms_the_run_with_the_ids_it_read() {
        assert_eq!(
            requests_after("run confirm ready"),
            Some(command_packets(RUN_CONFIRM))
        );
    }

    #[test]
    fn conversation_asks_for_todays_workouts_once_the_run_is_confirmed() {
        assert_eq!(
            requests_after("run confirm accepted"),
            Some(vec![write(C6F02, &ONE_PACKET_HEADER)])
        );
    }

    #[test]
    fn conversation_writes_the_today_command() {
        assert_eq!(
            requests_after("today ids ready"),
            Some(vec![write(C6F02, &indexed(1, &bytes(TODAY_IDS_COMMAND)))])
        );
    }

    #[test]
    fn conversation_requests_the_ride_and_confirms_it_after_its_report() {
        assert_eq!(
            [
                requests_after("today ids packet 1"),
                requests_after("ride request ready"),
                requests_after("ride report"),
                requests_after("ride confirm ready"),
            ],
            [
                Some(vec![
                    write(C6F01, &WATCH_CONFIRM),
                    write(C6F02, &ONE_PACKET_HEADER)
                ]),
                Some(vec![write(C6F02, &indexed(1, &bytes(RIDE_REQUEST)))]),
                Some(vec![
                    write(C6F03, &WATCH_CONFIRM),
                    write(C6F02, &ONE_PACKET_HEADER)
                ]),
                Some(vec![write(C6F02, &indexed(1, &bytes(RIDE_CONFIRM)))]),
            ]
        );
    }

    #[test]
    fn conversation_finishes_when_the_watch_accepts_the_last_confirmation() {
        assert_eq!(
            progress_after("ride confirm accepted")
                .map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn finishes_at_the_end_of_the_upload_when_the_watch_has_no_protobuf_service() {
        let mut session = legacy_watch(FIRST_PAIRING);
        let _ = session.handle(notified(C0003, &BIND_ACCEPTED));

        assert_eq!(
            session
                .handle(notified(C0003, &SYNC_COMPLETE))
                .ok()
                .map(|progress| progress.finished),
            Some(true)
        );
    }

    #[test]
    fn conversation_turns_every_pushed_report_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let heart_rate = |bpm| Measurement::HeartRate { bpm };

        assert_eq!(
            samples,
            Ok(vec![
                sample(1_795_804_200, 1_795_807_800, Measurement::StepCount(100)),
                sample(1_795_807_800, 1_795_811_400, Measurement::StepCount(0)),
                sample(1_795_811_400, 1_795_815_000, Measurement::StepCount(250)),
                sample(
                    1_795_888_800,
                    1_795_898_700,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    1_795_898_700,
                    1_795_914_900,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(1_795_840_200, 1_795_840_500, heart_rate(72)),
                sample(1_795_840_500, 1_795_840_800, heart_rate(75)),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::OxygenSaturation { percent: 97 }
                ),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::SkinTemperature { deci_celsius: 366 }
                ),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::Stress { score: 40 }
                ),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::BloodPressure {
                        systolic_mmhg: 120,
                        diastolic_mmhg: 80
                    }
                ),
                sample(
                    RUN_STARTED_AT,
                    RUN_STARTED_AT + 1_800,
                    Measurement::Distance { meters: 5_000 }
                ),
                sample(
                    RUN_STARTED_AT,
                    RUN_STARTED_AT + 1_800,
                    Measurement::ActiveEnergy { joules: 1_305_408 }
                ),
                sample(
                    RIDE_STARTED_AT,
                    RIDE_STARTED_AT + 3_600,
                    Measurement::Distance { meters: 21_000 }
                ),
                sample(
                    RIDE_STARTED_AT,
                    RIDE_STARTED_AT + 3_600,
                    Measurement::ActiveEnergy { joules: 2_928_800 }
                ),
            ])
        );
    }

    const MEASURE_START: [u8; 14] = [
        0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x19, 0x00, 0x01, 0x01,
    ];
    const MEASURE_STOP: [u8; 14] = [
        0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x19, 0x00, 0x01, 0x00,
    ];
    const ONE_KEY_72_BPM: [u8; 14] = [
        0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x0B, 0x00, 0x01, 0x48,
    ];
    const ONE_KEY_NO_RESULT: [u8; 14] = [
        0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x0B, 0x00, 0x01, 0x00,
    ];
    const MEASURE_ANSWER: [u8; 15] = [
        0xAB, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0xAC, 0x00, 0x02, 0x19, 0x00,
    ];

    fn session_clock() -> UnixSeconds {
        UnixSeconds(1_796_000_000)
    }

    fn live_session() -> ZhNavPlusSession {
        let live = LiveSettings {
            measurement: LiveMeasurement::HeartRate,
            clock: session_clock,
        };
        ZhNavPlusSession::live(FIRST_PAIRING, live).expect("heart rate streams")
    }

    fn bound_reply() -> Vec<u8> {
        with_value(&BIND_ACCEPTED, &[0x01, 0x01])
    }

    /// A live session on a legacy watch whose clock is set and whose measurement has started.
    fn measuring() -> ZhNavPlusSession {
        let mut session = live_session();
        let _ = session.handle(Event::Connected {
            characteristics: vec![C0002, C0003],
        });
        let _ = session.handle(notified(C0003, &bound_reply()));
        session
    }

    #[test]
    fn starts_the_measurement_after_the_clock_on_a_legacy_watch() {
        let mut session = live_session();
        let _ = session.handle(Event::Connected {
            characteristics: vec![C0002, C0003],
        });

        assert_eq!(
            requests(session.handle(notified(C0003, &bound_reply()))),
            Some(vec![
                write(C0002, &SET_TIME),
                interval(),
                write(C0002, &SET_TIME_ZONE),
                interval(),
                write(C0002, &MEASURE_START),
                interval(),
            ])
        );
    }

    #[test]
    fn holds_the_start_for_the_device_answers_on_a_big_data_watch() {
        let mut session = live_session();
        let _ = session.handle(Event::Connected {
            characteristics: vec![C0002, C0003, C2002, C2003],
        });
        let _ = session.handle(notified(C2003, &bound_reply()));
        let _ = session.handle(notified(C2003, &DEVICE_ANSWER));

        assert_eq!(
            requests(session.handle(notified(C2003, &DEVICE_ANSWER))),
            Some(vec![write(C2002, &MEASURE_START), interval()])
        );
    }

    #[test]
    fn dates_the_on_demand_heart_rate_by_the_clock() {
        let mut session = measuring();

        assert_eq!(
            session
                .handle(notified(C0003, &ONE_KEY_72_BPM))
                .map(|progress| progress.samples)
                .ok(),
            Some(vec![Sample {
                start: session_clock(),
                end: session_clock(),
                measurement: Measurement::HeartRate { bpm: 72 },
            }])
        );
    }

    #[test]
    fn skips_a_result_of_zero() {
        let mut session = measuring();

        assert_eq!(
            session
                .handle(notified(C0003, &ONE_KEY_NO_RESULT))
                .map(|progress| progress.samples)
                .ok(),
            Some(vec![])
        );
    }

    #[test]
    fn stops_the_measurement_once_it_has_a_result() {
        let mut session = measuring();

        assert_eq!(
            requests(session.handle(notified(C0003, &ONE_KEY_72_BPM))),
            Some(vec![write(C0002, &MEASURE_STOP), interval()])
        );
    }

    #[test]
    fn finishes_once_the_watch_answers_the_stop() {
        let mut session = measuring();
        let _ = session.handle(notified(C0003, &ONE_KEY_72_BPM));

        assert_eq!(
            session
                .handle(notified(C0003, &MEASURE_ANSWER))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn keeps_waiting_when_the_watch_answers_another_command() {
        let mut session = measuring();
        let _ = session.handle(notified(C0003, &ONE_KEY_72_BPM));

        assert_eq!(
            session
                .handle(notified(C0003, &DEVICE_ANSWER))
                .map(|progress| progress.finished)
                .ok(),
            Some(false)
        );
    }

    #[test]
    fn sends_the_stop_once_stopped_while_measuring() {
        let mut session = measuring();

        assert_eq!(
            requests(session.stop()),
            Some(vec![write(C0002, &MEASURE_STOP), interval()])
        );
    }

    #[test]
    fn finishes_once_the_watch_answers_a_stop_the_app_sent() {
        let mut session = measuring();
        let _ = session.stop();

        assert_eq!(
            session
                .handle(notified(C0003, &MEASURE_ANSWER))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_before_measuring() {
        let mut session = live_session();

        assert_eq!(
            session.stop().map(|progress| progress.finished).ok(),
            Some(true)
        );
    }

    #[test]
    fn refuses_a_live_measurement_it_cannot_stream() {
        let live = LiveSettings {
            measurement: LiveMeasurement::Ecg,
            clock: session_clock,
        };

        assert_eq!(
            ZhNavPlusSession::live(FIRST_PAIRING, live).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Ecg))
        );
    }
}
