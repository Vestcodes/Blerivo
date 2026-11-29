use super::Error;
use super::commands::{
    BindAnswer, bind_inquiry_command, bind_request_command, set_time_command, set_time_zone_command,
};
use super::frame::{ChecksumMode, FrameAssembler, decode_frame};
use super::link::{Link, Pacing};
use super::report::{Report, decode_report};
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError, Uuid};
use crate::time::{LocalDateTime, UtcOffset};

const BIG_DATA_SERVICE: Uuid = Uuid::short(0x2001);
const LEGACY_REPLIES: Uuid = Uuid::short(0x0003);
const BIG_DATA_REPLIES: Uuid = Uuid::short(0x2003);
const PROTOBUF_REPLIES: Uuid = Uuid(0x1618_6F01_0000_1000_8000_0080_7F9B_34FB);
const PROTOBUF_CONTROL: Uuid = Uuid(0x1618_6F02_0000_1000_8000_0080_7F9B_34FB);
const SPORT_RECORDS: Uuid = Uuid(0x1618_6F03_0000_1000_8000_0080_7F9B_34FB);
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

/// Whether this phone has bound the watch before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    /// The wearer accepts the bind on the watch, so the app's timeout must leave them time.
    First,
    /// The session asks whether the watch is still bound.
    Reconnect,
}

impl Pairing {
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

/// One ZH NavPlus daily sync: bind, set the clock, then take the reports the watch pushes until it is done.
pub struct ZhNavPlusSession {
    config: SessionConfig,
    replies: FrameAssembler,
    step: Step,
}

enum Step {
    AwaitingServices,
    Binding(Link),
    Syncing(Link),
    Finished,
}

impl Step {
    fn hears(&self, characteristic: Characteristic) -> bool {
        match self {
            Step::Binding(link) | Step::Syncing(link) => link.hears(characteristic),
            Step::AwaitingServices | Step::Finished => false,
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
            replies: FrameAssembler::default(),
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
            ) if step.hears(characteristic) => self.join_chunk(step, &value),
            (step, _) => unchanged(step),
        }
    }

    fn connect(&self, characteristics: &[Characteristic]) -> Advance {
        let link = open_link(characteristics)?;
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
    fn take_frame(&self, step: Step, bytes: &[u8]) -> Advance {
        let frame = decode_frame(bytes, UPLOAD_CHECKSUM)?;
        match decode_report(&frame) {
            Ok(report) => self.take_report(step, report),
            Err(Error::UnsupportedReport { .. } | Error::InvalidDate { .. }) => unchanged(step),
            Err(error) => Err(error.into()),
        }
    }

    fn take_report(&self, step: Step, report: Report) -> Advance {
        match (step, report) {
            (Step::Binding(link), Report::Bind(answer)) => self.bound(link, answer),
            (Step::Syncing(link), report) => take_upload(link, report),
            (step, _) => unchanged(step),
        }
    }

    fn bound(&self, link: Link, answer: BindAnswer) -> Advance {
        match answer {
            BindAnswer::Accepted | BindAnswer::Bound => self.set_clock(link),
            BindAnswer::Refused => Err(Error::BindRefused.into()),
            BindAnswer::NotBound => Err(Error::NotBound.into()),
        }
    }

    /// set_time is all the vendor app sends before the watch pushes its stored reports.
    fn set_clock(&self, mut link: Link) -> Advance {
        let frames = vec![
            set_time_command(self.config.now)?,
            set_time_zone_command(self.config.offset)?,
        ];
        let requests = link.send_in_turn(frames);
        Ok((Step::Syncing(link), requesting(requests)))
    }
}

impl Session for ZhNavPlusSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

fn take_upload(mut link: Link, report: Report) -> Advance {
    match report {
        Report::SyncComplete => Ok((Step::Finished, finished())),
        Report::DeviceAnswer(_) => {
            let requests = link.answered();
            Ok((Step::Syncing(link), requesting(requests)))
        }
        _ => unchanged(Step::Syncing(link)),
    }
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
    fn sets_the_time_and_time_zone_once_the_wearer_accepts() {
        let mut session = legacy_watch(FIRST_PAIRING);

        assert_eq!(
            requests(session.handle(notified(C0003, &BIND_ACCEPTED))),
            Some(vec![
                write(C0002, &SET_TIME),
                interval(),
                write(C0002, &SET_TIME_ZONE),
                interval(),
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
    fn finishes_when_the_watch_ends_its_upload() {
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
}
