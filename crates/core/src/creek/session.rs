use std::iter;

use super::link::Link;
use super::{
    BINDING, BindOutcome, CONNECT_STATUS, DEVICE, Error, Message, MessageAssembler, Sequence, TIME,
    WatchTime, bind_request, decode_bind_reply, decode_transfer_size, device_info_request,
    set_time_request, transfer_size_request,
};
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError};
use crate::time::{LocalDateTime, UtcOffset};

const SUCCESS: u8 = 0;

/// The app's user id; the watch keeps the id it was bound with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserId(pub Vec<u8>);

/// What the phone knows before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, which turns `now` into the epoch seconds the clock also carries.
    pub offset: UtcOffset,
    /// NoiseFit binds with it on every connect.
    pub user_id: UserId,
}

/// One Creek connect: bind, read the device info and transfer size, then set the clock.
pub struct CreekSession {
    config: SessionConfig,
    replies: MessageAssembler,
    step: Step,
}

enum Step {
    AwaitingServices,
    Linked(Link, Stage),
    Finished,
}

enum Stage {
    Binding,
    ReadingDeviceInfo,
    ReadingTransferSize,
    SettingClock,
}

type Advance = Result<(Step, Progress), SessionError>;

impl CreekSession {
    pub fn new(config: SessionConfig) -> Self {
        CreekSession {
            config,
            replies: MessageAssembler::default(),
            step: Step::AwaitingServices,
        }
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                self.connect(&characteristics)
            }
            (Step::Linked(link, stage), event) => self.take_link_event(link, stage, event),
            (step, _) => unchanged(step),
        }
    }

    /// Notifications first, then the bind NoiseFit sends on every connect.
    fn connect(&self, characteristics: &[Characteristic]) -> Advance {
        let mut link = Link::for_watch(characteristics)?;
        let subscription = Request::Subscribe(link.replies());
        let bind = link.send(|sequence| bind_request(sequence, &self.config.user_id.0));
        let requests = iter::once(subscription).chain(bind).collect();
        Ok((Step::Linked(link, Stage::Binding), requesting(requests)))
    }

    fn take_link_event(&mut self, link: Link, stage: Stage, event: Event) -> Advance {
        match event {
            Event::Notified {
                characteristic,
                value,
            } if link.carries_replies(characteristic) => self.join_packet(link, stage, &value),
            _ => unchanged(Step::Linked(link, stage)),
        }
    }

    /// A packet that does not complete a message, or cannot start one, is nothing a stage waits for.
    fn join_packet(&mut self, link: Link, stage: Stage, packet: &[u8]) -> Advance {
        match self.replies.push(packet) {
            Ok(Some(message)) => self.take_message(link, stage, &message),
            Ok(None) | Err(_) => unchanged(Step::Linked(link, stage)),
        }
    }

    /// Replies match requests by command; NoiseFit reads the device info, though the sync uses none of it.
    fn take_message(&self, link: Link, stage: Stage, message: &Message) -> Advance {
        match stage {
            Stage::Binding if message.command == BINDING => {
                bound(link, decode_bind_reply(&message.payload)?.outcome)
            }
            Stage::ReadingDeviceInfo if message.command == DEVICE => {
                sending(link, Stage::ReadingTransferSize, transfer_size_request)
            }
            Stage::ReadingTransferSize if message.command == CONNECT_STATUS => {
                let transfer_size = decode_transfer_size(&message.payload)?;
                self.set_clock(link.with_transfer_size(transfer_size)?)
            }
            Stage::SettingClock if message.command == TIME => clock_set(message.code),
            stage => unchanged(Step::Linked(link, stage)),
        }
    }

    /// A clock outside 1970 to 2106 goes without the epoch seconds.
    fn set_clock(&self, link: Link) -> Advance {
        let time = WatchTime {
            local: self.config.now,
            utc: self.config.now.instant(self.config.offset),
        };
        sending(link, Stage::SettingClock, |sequence| {
            set_time_request(sequence, time, self.config.offset)
        })
    }
}

impl Session for CreekSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// NoiseFit finishes pairing on SUCCESS or BOUND and fails it on FAILED or NEED_CHARGING; other flags are not final.
fn bound(link: Link, outcome: BindOutcome) -> Advance {
    match outcome {
        BindOutcome::Succeeded | BindOutcome::AlreadyBound => {
            sending(link, Stage::ReadingDeviceInfo, device_info_request)
        }
        BindOutcome::Failed | BindOutcome::NeedsCharging => {
            Err(Error::BindRefused { outcome }.into())
        }
        BindOutcome::Requested
        | BindOutcome::SaveData
        | BindOutcome::Account
        | BindOutcome::Other(_) => unchanged(Step::Linked(link, Stage::Binding)),
    }
}

/// The watch answers the clock with the header's result code alone; NoiseFit fails on anything but success.
fn clock_set(code: u8) -> Advance {
    if code == SUCCESS {
        Ok((Step::Finished, finished()))
    } else {
        Err(Error::ClockRejected { code }.into())
    }
}

fn sending(mut link: Link, stage: Stage, message: impl FnOnce(Sequence) -> Vec<u8>) -> Advance {
    let requests = link.send(message);
    Ok((Step::Linked(link, stage), requesting(requests)))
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
    use crate::session::Uuid;

    const CREEK_SERVICE: Uuid = Uuid::short(0x0FF0);
    const COMMANDS: Characteristic = Characteristic {
        service: CREEK_SERVICE,
        uuid: Uuid::short(0x0001),
    };
    const REPLIES: Characteristic = Characteristic {
        service: CREEK_SERVICE,
        uuid: Uuid::short(0x0002),
    };
    const BATTERY_LEVEL: Characteristic = Characteristic {
        service: Uuid::short(0x180F),
        uuid: Uuid::short(0x2A19),
    };
    const NOVEMBER_29_2026_14_05_30: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 14,
        minute: 5,
        second: 30,
    };
    const BOUND_REPLY: [u8; 17] = [
        0xC1, 0x00, 0x01, 0x01, 0x00, 0x05, 0x0F, 0x00, 0x00, 0x00, 0x00, 0x08, 0x01, 0x10, 0x02,
        0xAB, 0xCD,
    ];
    const BIND_FLAG_INDEX: usize = 14;
    const DEVICE_INFO: [u8; 15] = [
        0xC1, 0x01, 0x01, 0x01, 0x00, 0x01, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x08, 0x4D, 0xAB, 0xCD,
    ];
    const TRANSFER_SIZE: [u8; 17] = [
        0xC1, 0x02, 0x01, 0x01, 0x00, 0x22, 0x0F, 0x00, 0x00, 0x00, 0x00, 0x08, 0x01, 0x10, 0x17,
        0xAB, 0xCD,
    ];
    const DEVICE_INFO_REQUEST: [u8; 13] = [
        0xC1, 0x01, 0x01, 0x01, 0x00, 0x01, 0x0B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];

    fn config() -> SessionConfig {
        SessionConfig {
            now: NOVEMBER_29_2026_14_05_30,
            offset: UtcOffset { minutes: 330 },
            user_id: UserId(b"1029384756".to_vec()),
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
            with_response: false,
        }
    }

    fn bind_reply(flag: u8) -> Event {
        let mut reply = BOUND_REPLY;
        reply[BIND_FLAG_INDEX] = flag;
        notified(&reply)
    }

    fn binding_session() -> CreekSession {
        let mut session = CreekSession::new(config());
        let _ = session.handle(Event::Connected {
            characteristics: vec![COMMANDS, REPLIES],
        });
        session
    }

    fn clock_reply(code: u8) -> [u8; 13] {
        [
            0xC1, 0x04, 0x01, 0x01, 0x00, 0x02, 0x0B, 0x00, 0x00, 0x00, code, 0xAB, 0xCD,
        ]
    }

    fn clock_setting_session() -> CreekSession {
        let mut session = binding_session();
        for reply in [
            BOUND_REPLY.to_vec(),
            DEVICE_INFO.to_vec(),
            TRANSFER_SIZE.to_vec(),
        ] {
            let _ = session.handle(notified(&reply));
        }
        session
    }

    fn creek_error(result: Result<Progress, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_watch_without_the_command_characteristic() {
        let result = CreekSession::new(config()).handle(Event::Connected {
            characteristics: vec![REPLIES],
        });

        assert_eq!(
            creek_error(result),
            Some(Error::MissingCharacteristic { contains: "0001" })
        );
    }

    #[test]
    fn reads_the_device_info_of_a_watch_bound_before() {
        let progress = binding_session().handle(bind_reply(3));

        assert_eq!(
            progress.map(|progress| progress.requests).ok(),
            Some(vec![write(&DEVICE_INFO_REQUEST)])
        );
    }

    #[test]
    fn waits_while_the_watch_asks_to_confirm_the_bind() {
        let progress = binding_session().handle(bind_reply(0));

        assert_eq!(progress.ok(), Some(Progress::default()));
    }

    #[test]
    fn fails_when_the_bind_fails() {
        let result = binding_session().handle(bind_reply(1));

        assert_eq!(
            creek_error(result),
            Some(Error::BindRefused {
                outcome: BindOutcome::Failed
            })
        );
    }

    #[test]
    fn fails_when_the_watch_needs_charging_to_bind() {
        let result = binding_session().handle(bind_reply(6));

        assert_eq!(
            creek_error(result),
            Some(Error::BindRefused {
                outcome: BindOutcome::NeedsCharging
            })
        );
    }

    #[test]
    fn rejects_a_bind_reply_without_its_flag() {
        let result = binding_session().handle(notified(&[
            0xC1, 0x00, 0x01, 0x01, 0x00, 0x05, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x08, 0x01, 0xAB,
            0xCD,
        ]));

        assert_eq!(creek_error(result), Some(Error::MissingField { number: 2 }));
    }

    #[test]
    fn fails_when_the_watch_rejects_the_clock() {
        let mut session = clock_setting_session();
        let result = session.handle(notified(&clock_reply(3)));

        assert_eq!(creek_error(result), Some(Error::ClockRejected { code: 3 }));
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![BATTERY_LEVEL, COMMANDS, REPLIES],
                },
            ),
            ("subscribed", Event::Subscribed(REPLIES)),
            ("bind written", Event::Written(COMMANDS)),
            ("bound", notified(&BOUND_REPLY)),
            ("device info written", Event::Written(COMMANDS)),
            (
                "battery level",
                Event::Notified {
                    characteristic: BATTERY_LEVEL,
                    value: vec![0x57],
                },
            ),
            (
                "live totals",
                notified(&[
                    0xC1, 0x05, 0x01, 0x01, 0x02, 0x44, 0x0E, 0x00, 0x00, 0x00, 0x00, 0x10, 0xC0,
                    0x3E, 0xAB, 0xCD,
                ]),
            ),
            ("file transfer packet", notified(&[0xD1, 0x00])),
            (
                "device info start",
                notified(&[
                    0xC1, 0x01, 0x01, 0x01, 0x00, 0x01, 0x13, 0x00, 0x00, 0x00, 0x00, 0x08, 0x4D,
                    0x10,
                ]),
            ),
            (
                "device info end",
                notified(&[0xC3, 0x01, 0x01, 0x18, 0x02, 0x20, 0x03, 0xAB, 0xCD]),
            ),
            ("transfer size", notified(&TRANSFER_SIZE)),
            ("late inquiry written", Event::Written(COMMANDS)),
            ("first clock packet written", Event::Written(COMMANDS)),
            ("last clock packet written", Event::Written(COMMANDS)),
            ("clock set", notified(&clock_reply(0))),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = CreekSession::new(config());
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

    #[test]
    fn conversation_subscribes_then_binds_with_the_whole_frame() {
        assert_eq!(
            progress_after("connected").map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(REPLIES),
                write(&[
                    0xC1, 0x00, 0x01, 0x01, 0x00, 0x05, 0x1B, 0x00, 0x00, 0x00, 0x00, 0x08, 0x01,
                    0x18, 0x00, 0x22, 0x0A, 0x31, 0x30, 0x32, 0x39, 0x33, 0x38, 0x34, 0x37, 0x35,
                    0x36
                ]),
            ])
        );
    }

    #[test]
    fn conversation_reads_the_device_info_once_bound() {
        assert_eq!(
            progress_after("bound").map(|progress| progress.requests),
            Some(vec![write(&DEVICE_INFO_REQUEST)])
        );
    }

    #[test]
    fn conversation_asks_the_transfer_size_once_the_device_info_is_joined() {
        assert_eq!(
            progress_after("device info end").map(|progress| progress.requests),
            Some(vec![write(&[
                0xC1, 0x02, 0x01, 0x01, 0x00, 0x22, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x08, 0x01
            ])])
        );
    }

    #[test]
    fn conversation_sets_the_clock_in_packets_of_the_transfer_size() {
        assert_eq!(
            progress_after("transfer size").map(|progress| progress.requests),
            Some(vec![
                write(&[
                    0xC1, 0x03, 0x01, 0x01, 0x00, 0x02, 0x27, 0x00, 0x00, 0x00, 0x00, 0x08, 0x02,
                    0x12, 0x18, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18
                ]),
                write(&[
                    0xC3, 0x03, 0x1D, 0x20, 0x0E, 0x28, 0x05, 0x30, 0x1E, 0x38, 0x06, 0x40, 0xD2,
                    0xC7, 0xAF, 0xD8, 0x06, 0x48, 0xCA, 0x02
                ]),
            ])
        );
    }

    #[test]
    fn conversation_ignores_what_no_stage_waits_for() {
        let ignored = [
            "subscribed",
            "bind written",
            "battery level",
            "live totals",
            "file transfer packet",
            "device info start",
            "late inquiry written",
            "first clock packet written",
            "last clock packet written",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_finishes_without_samples_once_the_watch_acknowledges_the_clock() {
        assert_eq!(progress_after("clock set"), Some(finished()));
    }
}
