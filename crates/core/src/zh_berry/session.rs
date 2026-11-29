use super::Error;
use super::frame::{Event as FrameEvent, FileType, Frame, Packet};
use super::history::{
    FitnessRecordId, daily_id_list_command, decode_fitness_id_list, decode_upload_status,
};
use super::link::{Link, SERIAL_STREAM};
use super::private::{
    BindStatus, Binding, DeviceIdentity, ProtocolInfo, UserIdentity, bind_command,
    bind_success_command, decode_bind_status, decode_bind_success_status, decode_device_identity,
    decode_protocol_info, get_protocol_command, set_user_id_command,
};
use super::sewear::set_time_command;
use super::sync::DailyUpload;
use super::token::WatchToken;
use crate::session::{Characteristic, Event, Progress, Request, SavedState, Session, SessionError};
use crate::time::{LocalDateTime, UnixSeconds, UtcOffset};

const SERIAL_PORT_UUID: u16 = 0x1101;

/// What the phone knows before it connects; the watch lists every record it holds, so there is no depth to ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, sent with the time and used to place the daily records.
    pub offset: UtcOffset,
    /// The token saved after the last bind (`WatchToken::from_saved_state`), or a new one for a first bind.
    pub token: WatchToken,
    /// The phone model (`Build.MODEL`); the vendor strips its whitespace.
    pub phone_name: String,
    /// The Android version (`Build.VERSION.RELEASE`).
    pub system_version: String,
}

impl SessionConfig {
    fn identity(&self) -> UserIdentity {
        UserIdentity {
            token: self.token.as_str().to_owned(),
            phone_name: self.phone_name.clone(),
            system_version: self.system_version.clone(),
        }
    }

    fn now_instant(&self) -> Result<UnixSeconds, Error> {
        self.now.instant(self.offset).ok_or(Error::ClockOutOfRange)
    }
}

/// One ZH Berry sync over SPP as characteristic 1101/1101: `Connected` when the socket opens, writes as bytes, reads as `Notified`.
pub struct ZhBerrySession {
    config: SessionConfig,
    link: Link,
    step: Step,
    bound: bool,
}

enum Step {
    AwaitingSocket,
    CheckingProtocol,
    Identifying,
    /// The wearer may have to confirm on the watch, so the app's timeout must leave them time.
    Binding,
    ConfirmingBind,
    ListingRecords,
    Uploading(DailyUpload),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl ZhBerrySession {
    pub fn new(config: SessionConfig) -> Self {
        ZhBerrySession {
            config,
            link: Link::default(),
            step: Step::AwaitingSocket,
            bound: false,
        }
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingSocket, Event::Connected { characteristics }) => {
                self.connect(&characteristics)
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if characteristic == SERIAL_STREAM => self.receive(step, &value),
            (step, _) => unchanged(step),
        }
    }

    /// The first command on a new link asks for the protocol version.
    fn connect(&mut self, characteristics: &[Characteristic]) -> Advance {
        if !characteristics.contains(&SERIAL_STREAM) {
            return Err(Error::MissingCharacteristic {
                uuid: SERIAL_PORT_UUID,
            }
            .into());
        }
        let request = self.link.send_private(&get_protocol_command())?;
        Ok((Step::CheckingProtocol, requesting(vec![request])))
    }

    fn receive(&mut self, step: Step, bytes: &[u8]) -> Advance {
        let packets = self.link.receive(bytes)?;
        packets
            .into_iter()
            .try_fold((step, Progress::default()), |(step, progress), packet| {
                let (step, next) = self.take_packet(step, packet)?;
                Ok((step, merged(progress, next)))
            })
    }

    /// Every watch frame is acknowledged before the session answers it; file packets are not.
    fn take_packet(&mut self, step: Step, packet: Packet) -> Advance {
        match (step, packet) {
            (step, Packet::Frame(frame)) => {
                let ask = self.link.ask(frame.serial);
                let (step, progress) = self.take_frame(step, &frame)?;
                Ok((step, acknowledged(ask, progress)))
            }
            (Step::Uploading(mut upload), Packet::FileHeader(header)) => {
                upload.start(header);
                unchanged(Step::Uploading(upload))
            }
            (Step::Uploading(mut upload), Packet::FileChunk(chunk)) => {
                upload.append(&chunk)?;
                unchanged(Step::Uploading(upload))
            }
            (step, _) => unchanged(step),
        }
    }

    fn take_frame(&mut self, step: Step, frame: &Frame) -> Advance {
        let data = &frame.data;
        match (step, frame.event) {
            (Step::CheckingProtocol, FrameEvent::Private) => {
                match expected(decode_protocol_info(data))? {
                    Some(info) => self.check_protocol(info),
                    None => unchanged(Step::CheckingProtocol),
                }
            }
            (Step::Identifying, FrameEvent::Private) => {
                match expected(decode_device_identity(data))? {
                    Some(identity) => self.identified(identity),
                    None => unchanged(Step::Identifying),
                }
            }
            (Step::Binding, FrameEvent::Private) => match expected(decode_bind_status(data))? {
                Some(status) => self.bind_answered(status),
                None => unchanged(Step::Binding),
            },
            (Step::ConfirmingBind, FrameEvent::Private) => {
                match expected(decode_bind_success_status(data))? {
                    Some(_) => self.bound(),
                    None => unchanged(Step::ConfirmingBind),
                }
            }
            (Step::ListingRecords, FrameEvent::Protobuf) => {
                match expected(decode_fitness_id_list(data))? {
                    Some(ids) => self.listed(ids),
                    None => unchanged(Step::ListingRecords),
                }
            }
            (Step::Uploading(upload), FrameEvent::Protobuf) => {
                self.take_upload_status(upload, data)
            }
            (step, _) => unchanged(step),
        }
    }

    /// The vendor app disconnects from any protocol but 1.0.0.
    fn check_protocol(&mut self, info: ProtocolInfo) -> Advance {
        if !info.is_supported() {
            return Err(Error::UnsupportedProtocol {
                version: info.protocol_version,
            }
            .into());
        }
        let request = self
            .link
            .send_private(&set_user_id_command(&self.config.identity())?)?;
        Ok((Step::Identifying, requesting(vec![request])))
    }

    fn identified(&mut self, identity: DeviceIdentity) -> Advance {
        match identity.binding {
            Binding::BoundToThisUser => self.bound(),
            Binding::BoundToAnotherUser => Err(Error::BoundToAnotherPhone.into()),
            Binding::Unbound => {
                let request = self.link.send_private(&bind_command())?;
                Ok((Step::Binding, requesting(vec![request])))
            }
        }
    }

    fn bind_answered(&mut self, status: BindStatus) -> Advance {
        match status {
            BindStatus::Accepted => {
                let request = self.link.send_private(&bind_success_command())?;
                Ok((Step::ConfirmingBind, requesting(vec![request])))
            }
            BindStatus::Refused { code } => Err(Error::BindRefused { code }.into()),
        }
    }

    /// The vendor app treats any answer to the bind confirmation as bound and keeps the token.
    fn bound(&mut self) -> Advance {
        self.bound = true;
        let set_time = set_time_command(self.config.now_instant()?, self.config.offset);
        let requests = vec![
            self.link.send_sewear(&set_time)?,
            self.link.send_sewear(&daily_id_list_command())?,
        ];
        Ok((Step::ListingRecords, requesting(requests)))
    }

    /// Nothing is asked of a watch that holds no records: the facts do not say how it takes an empty request.
    fn listed(&mut self, ids: Vec<FitnessRecordId>) -> Advance {
        if ids.is_empty() {
            return Ok((Step::Finished, finished()));
        }
        let upload = DailyUpload::new(ids);
        let request = self.link.send_sewear(&upload.request())?;
        Ok((Step::Uploading(upload), requesting(vec![request])))
    }

    /// As the vendor does, the parsed records are deleted with 11/139, without waiting for a reply.
    fn take_upload_status(&mut self, upload: DailyUpload, sewear: &[u8]) -> Advance {
        match expected(decode_upload_status(sewear))? {
            Some(status) if status.file_type == FileType::Daily => {
                let uploaded = upload.finish(status.outcome, self.config.offset)?;
                let requests = uploaded
                    .delete_command()
                    .map(|delete| self.link.send_sewear(&delete))
                    .into_iter()
                    .collect::<Result<_, _>>()?;
                Ok((
                    Step::Finished,
                    Progress {
                        requests,
                        samples: uploaded.samples,
                        finished: true,
                    },
                ))
            }
            _ => unchanged(Step::Uploading(upload)),
        }
    }
}

impl Session for ZhBerrySession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    fn saved_state(&self) -> Option<SavedState> {
        self.bound.then(|| self.config.token.to_saved_state())
    }
}

/// A reply to another command is nothing the step waits for.
fn expected<T>(reply: Result<T, Error>) -> Result<Option<T>, Error> {
    match reply {
        Ok(value) => Ok(Some(value)),
        Err(Error::UnexpectedPrivateCommand { .. } | Error::UnexpectedCommand { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn acknowledged(ask: Request, progress: Progress) -> Progress {
    let requests = std::iter::once(ask).chain(progress.requests).collect();
    Progress {
        requests,
        ..progress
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
    use crate::readings::{Measurement, Sample, SleepStage};

    const GET_PROTOCOL: [u8; 13] = [
        0x66, 0x66, 0x48, 0x5A, 0x00, 0x03, 0x02, 0x04, 0x00, 0x01, 0x00, 0x00, 0x00,
    ];
    const SET_USER_ID: [u8; 31] = [
        0x66, 0x66, 0x48, 0x5A, 0x01, 0x03, 0x02, 0x16, 0x00, 0x02, 0x00, 0x12, 0x00, 0x06, 0x61,
        0x31, 0x62, 0x32, 0x63, 0x33, 0xBB, 0x06, 0x50, 0x69, 0x78, 0x65, 0x6C, 0x39, 0x02, 0x31,
        0x35,
    ];
    const BIND: [u8; 13] = [
        0x66, 0x66, 0x48, 0x5A, 0x02, 0x03, 0x02, 0x04, 0x00, 0x03, 0x00, 0x00, 0x00,
    ];
    const BIND_SUCCESS: [u8; 14] = [
        0x66, 0x66, 0x48, 0x5A, 0x03, 0x03, 0x02, 0x05, 0x00, 0x04, 0x00, 0x01, 0x00, 0x01,
    ];
    const SET_TIME_AS_FRAME_2: [u8; 25] = [
        0x66, 0x66, 0x48, 0x5A, 0x02, 0x01, 0x03, 0x10, 0x00, 0x08, 0x03, 0x10, 0x00, 0x32, 0x0A,
        0x0A, 0x08, 0x08, 0xC8, 0xD4, 0xAE, 0xD8, 0x06, 0x10, 0x2C,
    ];
    const SET_TIME_AS_FRAME_4: [u8; 25] = [
        0x66, 0x66, 0x48, 0x5A, 0x04, 0x01, 0x03, 0x10, 0x00, 0x08, 0x03, 0x10, 0x00, 0x32, 0x0A,
        0x0A, 0x08, 0x08, 0xC8, 0xD4, 0xAE, 0xD8, 0x06, 0x10, 0x2C,
    ];
    const DAILY_ID_LIST_AS_FRAME_3: [u8; 21] = [
        0x66, 0x66, 0x48, 0x5A, 0x03, 0x01, 0x03, 0x0C, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x05, 0xD2, 0x03, 0x02, 0x08, 0x0F,
    ];
    const DAILY_ID_LIST_AS_FRAME_5: [u8; 21] = [
        0x66, 0x66, 0x48, 0x5A, 0x05, 0x01, 0x03, 0x0C, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x05, 0xD2, 0x03, 0x02, 0x08, 0x0F,
    ];
    const PROTOCOL_1_0_0: [u8; 26] = [
        0x66, 0x66, 0x48, 0x5A, 0x00, 0x03, 0x02, 0x11, 0x00, 0x01, 0x00, 0x0D, 0x00, 0x34, 0x12,
        0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0x05, 0xE9, 0x00, 0x80,
    ];
    const PROTOCOL_1_1_0: [u8; 26] = [
        0x66, 0x66, 0x48, 0x5A, 0x00, 0x03, 0x02, 0x11, 0x00, 0x01, 0x00, 0x0D, 0x00, 0x34, 0x12,
        0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x02, 0x05, 0xE9, 0x00, 0x80,
    ];
    const UNBOUND: [u8; 34] = [
        0x66, 0x66, 0x48, 0x5A, 0x01, 0x03, 0x02, 0x19, 0x00, 0x02, 0x00, 0x15, 0x00, 0x34, 0x12,
        0x00, 0x00, 0x01, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16,
        0x02, 0xAB, 0xCD, 0x00,
    ];
    const BOUND_TO_ANOTHER_PHONE: [u8; 34] = [
        0x66, 0x66, 0x48, 0x5A, 0x01, 0x03, 0x02, 0x19, 0x00, 0x02, 0x00, 0x15, 0x00, 0x34, 0x12,
        0x00, 0x00, 0x01, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16,
        0x02, 0xAB, 0xCD, 0x40,
    ];
    const BOUND_TO_THIS_PHONE: [u8; 34] = [
        0x66, 0x66, 0x48, 0x5A, 0x01, 0x03, 0x02, 0x19, 0x00, 0x02, 0x00, 0x15, 0x00, 0x34, 0x12,
        0x00, 0x00, 0x01, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16,
        0x02, 0xAB, 0xCD, 0xC0,
    ];
    const BIND_ACCEPTED: [u8; 14] = [
        0x66, 0x66, 0x48, 0x5A, 0x02, 0x03, 0x02, 0x05, 0x00, 0x03, 0x00, 0x01, 0x00, 0x00,
    ];
    const BIND_REFUSED: [u8; 14] = [
        0x66, 0x66, 0x48, 0x5A, 0x02, 0x03, 0x02, 0x05, 0x00, 0x03, 0x00, 0x01, 0x00, 0x03,
    ];
    const BIND_CONFIRMED: [u8; 14] = [
        0x66, 0x66, 0x48, 0x5A, 0x03, 0x03, 0x02, 0x05, 0x00, 0x04, 0x00, 0x01, 0x00, 0x00,
    ];
    const SAVED_TOKEN: [u8; 7] = [0x01, 0x61, 0x31, 0x62, 0x32, 0x63, 0x33];

    fn config() -> SessionConfig {
        SessionConfig {
            now: LocalDateTime {
                year: 2026,
                month: 11,
                day: 29,
                hour: 10,
                minute: 0,
                second: 0,
            },
            offset: UtcOffset { minutes: 330 },
            token: WatchToken::new("a1b2c3"),
            phone_name: "Pixel 9".into(),
            system_version: "15".into(),
        }
    }

    fn write(value: &[u8]) -> Request {
        Request::Write {
            characteristic: SERIAL_STREAM,
            value: value.to_vec(),
            with_response: false,
        }
    }

    fn ask(serial: u8) -> Request {
        write(&[0x99, 0x99, 0x48, 0x5A, serial, 0x00, 0x00, 0x00])
    }

    fn notified(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: SERIAL_STREAM,
            value: value.to_vec(),
        }
    }

    /// A session that has opened the socket and heard each reply in turn.
    fn after(replies: &[&[u8]]) -> ZhBerrySession {
        let mut session = ZhBerrySession::new(config());
        let _ = session.handle(Event::Connected {
            characteristics: vec![SERIAL_STREAM],
        });
        for reply in replies {
            let _ = session.handle(notified(reply));
        }
        session
    }

    fn requests(progress: Result<Progress, SessionError>) -> Option<Vec<Request>> {
        progress.ok().map(|progress| progress.requests)
    }

    fn error(result: Result<Progress, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_socket_without_the_serial_port_characteristic() {
        let mut session = ZhBerrySession::new(config());
        let result = session.handle(Event::Connected {
            characteristics: Vec::new(),
        });

        assert_eq!(
            error(result),
            Some(Error::MissingCharacteristic { uuid: 0x1101 })
        );
    }

    #[test]
    fn asks_for_the_protocol_once_the_socket_opens() {
        let mut session = ZhBerrySession::new(config());
        let progress = session.handle(Event::Connected {
            characteristics: vec![SERIAL_STREAM],
        });

        assert_eq!(requests(progress), Some(vec![write(&GET_PROTOCOL)]));
    }

    #[test]
    fn sends_the_token_phone_and_version_once_the_protocol_is_1_0_0() {
        let mut session = after(&[]);

        assert_eq!(
            requests(session.handle(notified(&PROTOCOL_1_0_0))),
            Some(vec![ask(0x00), write(&SET_USER_ID)])
        );
    }

    #[test]
    fn rejects_a_watch_on_another_protocol() {
        let mut session = after(&[]);

        assert_eq!(
            error(session.handle(notified(&PROTOCOL_1_1_0))),
            Some(Error::UnsupportedProtocol {
                version: crate::zh_berry::Version {
                    major: 1,
                    minor: 1,
                    patch: 0
                }
            })
        );
    }

    #[test]
    fn rejects_protocol_info_too_short_to_read() {
        let mut session = after(&[]);
        let short = [
            0x66, 0x66, 0x48, 0x5A, 0x00, 0x03, 0x02, 0x04, 0x00, 0x01, 0x00, 0x00, 0x00,
        ];

        assert!(matches!(
            error(session.handle(notified(&short))),
            Some(Error::TooShort { .. })
        ));
    }

    #[test]
    fn sets_the_clock_then_lists_the_records_when_the_watch_knows_this_phone() {
        let mut session = after(&[&PROTOCOL_1_0_0]);

        assert_eq!(
            requests(session.handle(notified(&BOUND_TO_THIS_PHONE))),
            Some(vec![
                ask(0x01),
                write(&SET_TIME_AS_FRAME_2),
                write(&DAILY_ID_LIST_AS_FRAME_3)
            ])
        );
    }

    #[test]
    fn fails_when_the_watch_is_bound_to_another_phone() {
        let mut session = after(&[&PROTOCOL_1_0_0]);

        assert_eq!(
            error(session.handle(notified(&BOUND_TO_ANOTHER_PHONE))),
            Some(Error::BoundToAnotherPhone)
        );
    }

    #[test]
    fn asks_an_unbound_watch_to_bind() {
        let mut session = after(&[&PROTOCOL_1_0_0]);

        assert_eq!(
            requests(session.handle(notified(&UNBOUND))),
            Some(vec![ask(0x01), write(&BIND)])
        );
    }

    #[test]
    fn confirms_a_bind_the_watch_accepts() {
        let mut session = after(&[&PROTOCOL_1_0_0, &UNBOUND]);

        assert_eq!(
            requests(session.handle(notified(&BIND_ACCEPTED))),
            Some(vec![ask(0x02), write(&BIND_SUCCESS)])
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_bind() {
        let mut session = after(&[&PROTOCOL_1_0_0, &UNBOUND]);

        assert_eq!(
            error(session.handle(notified(&BIND_REFUSED))),
            Some(Error::BindRefused { code: 3 })
        );
    }

    #[test]
    fn saves_the_token_once_the_bind_is_confirmed() {
        let session = after(&[&PROTOCOL_1_0_0, &UNBOUND, &BIND_ACCEPTED, &BIND_CONFIRMED]);

        assert_eq!(
            session.saved_state(),
            Some(SavedState(SAVED_TOKEN.to_vec()))
        );
    }

    #[test]
    fn saves_the_token_when_the_watch_knows_this_phone() {
        let session = after(&[&PROTOCOL_1_0_0, &BOUND_TO_THIS_PHONE]);

        assert_eq!(
            session.saved_state(),
            Some(SavedState(SAVED_TOKEN.to_vec()))
        );
    }

    #[test]
    fn keeps_no_state_until_the_bind_is_confirmed() {
        let session = after(&[&PROTOCOL_1_0_0, &UNBOUND, &BIND_ACCEPTED]);

        assert_eq!(session.saved_state(), None);
    }

    #[test]
    fn rejects_a_clock_outside_the_unix_range() {
        let mut session = ZhBerrySession::new(SessionConfig {
            now: LocalDateTime {
                year: 1969,
                ..config().now
            },
            ..config()
        });
        let _ = session.handle(Event::Connected {
            characteristics: vec![SERIAL_STREAM],
        });
        let _ = session.handle(notified(&PROTOCOL_1_0_0));

        assert_eq!(
            error(session.handle(notified(&BOUND_TO_THIS_PHONE))),
            Some(Error::ClockOutOfRange)
        );
    }

    #[test]
    fn only_acknowledges_a_reply_to_another_command() {
        let mut session = after(&[]);

        assert_eq!(
            requests(session.handle(notified(&BIND_ACCEPTED))),
            Some(vec![ask(0x02)])
        );
    }

    #[test]
    fn ignores_what_is_not_a_watch_frame() {
        let mut session = after(&[]);
        let ignored = [
            notified(&[0x99, 0x99, 0x48, 0x5A, 0x00, 0x00, 0x00, 0x00]),
            notified(&[0x12, 0x34, 0x56, 0x78]),
            Event::Written(SERIAL_STREAM),
            Event::Notified {
                characteristic: Characteristic {
                    service: crate::session::Uuid::short(0x6666),
                    uuid: crate::session::Uuid::short(0x005E),
                },
                value: PROTOCOL_1_0_0.to_vec(),
            },
        ];

        assert_eq!(
            ignored
                .into_iter()
                .map(|event| session.handle(event).ok())
                .collect::<Vec<_>>(),
            vec![Some(Progress::default()); 4]
        );
    }

    const FITNESS_ID_LIST: [u8; 159] = [
        0x66, 0x66, 0x48, 0x5A, 0x05, 0x01, 0x03, 0x96, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x8E, 0x01, 0xDA, 0x03, 0x8A, 0x01, 0x0A, 0x87, 0x01, 0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA,
        0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10, 0x00, 0x18, 0x9C,
        0x02, 0x20, 0x01, 0x28, 0x91, 0x22, 0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1C, 0x20, 0x17, 0x28, 0x1E, 0x30, 0x00, 0x10, 0x01, 0x18, 0xF5, 0x06, 0x20, 0x01,
        0x28, 0xA2, 0x44, 0x0A, 0x18, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20,
        0x08, 0x28, 0x00, 0x30, 0x00, 0x10, 0x05, 0x18, 0x0F, 0x20, 0x01, 0x28, 0xB3, 0x66, 0x0A,
        0x1A, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30,
        0x00, 0x10, 0x02, 0x18, 0xDE, 0x02, 0x20, 0x01, 0x28, 0xC4, 0x88, 0x01, 0x0A, 0x19, 0x0A,
        0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x09, 0x28, 0x00, 0x30, 0x00, 0x10,
        0x03, 0x18, 0x14, 0x20, 0x01, 0x28, 0xD5, 0xAA, 0x01,
    ];
    const EMPTY_LIST: [u8; 19] = [
        0x66, 0x66, 0x48, 0x5A, 0x05, 0x01, 0x03, 0x0A, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x03, 0xDA, 0x03, 0x00,
    ];
    const REQUEST_UPLOAD: [u8; 166] = [
        0x66, 0x66, 0x48, 0x5A, 0x06, 0x01, 0x03, 0x9D, 0x00, 0x08, 0x0B, 0x10, 0x88, 0x01, 0x72,
        0x95, 0x01, 0xC2, 0x03, 0x91, 0x01, 0x08, 0x0F, 0x10, 0x01, 0x18, 0x92, 0x0C, 0x22, 0x87,
        0x01, 0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28,
        0x00, 0x30, 0x00, 0x10, 0x00, 0x18, 0x9C, 0x02, 0x20, 0x01, 0x28, 0x91, 0x22, 0x0A, 0x19,
        0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1C, 0x20, 0x17, 0x28, 0x1E, 0x30, 0x00,
        0x10, 0x01, 0x18, 0xF5, 0x06, 0x20, 0x01, 0x28, 0xA2, 0x44, 0x0A, 0x18, 0x0A, 0x0D, 0x08,
        0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x08, 0x28, 0x00, 0x30, 0x00, 0x10, 0x05, 0x18,
        0x0F, 0x20, 0x01, 0x28, 0xB3, 0x66, 0x0A, 0x1A, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10, 0x02, 0x18, 0xDE, 0x02, 0x20, 0x01,
        0x28, 0xC4, 0x88, 0x01, 0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D,
        0x20, 0x09, 0x28, 0x00, 0x30, 0x00, 0x10, 0x03, 0x18, 0x14, 0x20, 0x01, 0x28, 0xD5, 0xAA,
        0x01,
    ];
    /// Deletes the steps, sleep, spot SpO2 and heart rate records, not the offline heart rate the vendor cannot parse.
    const DELETE_CONVERTED_AS_FRAME_7: [u8; 131] = [
        0x66, 0x66, 0x48, 0x5A, 0x07, 0x01, 0x03, 0x7A, 0x00, 0x08, 0x0B, 0x10, 0x8B, 0x01, 0x72,
        0x73, 0xE2, 0x03, 0x70, 0x08, 0x0F, 0x12, 0x6C, 0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA, 0x0F,
        0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10, 0x00, 0x18, 0x9C, 0x02,
        0x20, 0x01, 0x28, 0x91, 0x22, 0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18,
        0x1C, 0x20, 0x17, 0x28, 0x1E, 0x30, 0x00, 0x10, 0x01, 0x18, 0xF5, 0x06, 0x20, 0x01, 0x28,
        0xA2, 0x44, 0x0A, 0x18, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x08,
        0x28, 0x00, 0x30, 0x00, 0x10, 0x05, 0x18, 0x0F, 0x20, 0x01, 0x28, 0xB3, 0x66, 0x0A, 0x1A,
        0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00,
        0x10, 0x02, 0x18, 0xDE, 0x02, 0x20, 0x01, 0x28, 0xC4, 0x88, 0x01,
    ];
    const UPLOAD_SUCCEEDED: [u8; 26] = [
        0x88, 0x88, 0x48, 0x5A, 0x21, 0x01, 0x03, 0x11, 0x00, 0x08, 0x0B, 0x10, 0x89, 0x01, 0x72,
        0x0A, 0xCA, 0x03, 0x07, 0x08, 0x0F, 0x10, 0x01, 0x18, 0x92, 0x0C,
    ];
    const LOG_UPLOAD_SUCCEEDED: [u8; 25] = [
        0x88, 0x88, 0x48, 0x5A, 0x21, 0x01, 0x03, 0x10, 0x00, 0x08, 0x0B, 0x10, 0x89, 0x01, 0x72,
        0x09, 0xCA, 0x03, 0x06, 0x08, 0x09, 0x10, 0x01, 0x18, 0x0A,
    ];
    const SET_TIME_REPLY: [u8; 13] = [
        0x66, 0x66, 0x48, 0x5A, 0x04, 0x01, 0x03, 0x04, 0x00, 0x08, 0x03, 0x10, 0x00,
    ];
    const BASIC_DATA_REPORT: [u8; 13] = [
        0x88, 0x88, 0x48, 0x5A, 0x10, 0x01, 0x03, 0x04, 0x00, 0x08, 0x08, 0x10, 0x05,
    ];
    const BOUND_PHONE_REPLIES: [&[u8]; 4] =
        [&PROTOCOL_1_0_0, &UNBOUND, &BIND_ACCEPTED, &BIND_CONFIRMED];
    const SPP_READ_LENGTH: usize = 1024;
    const FIRST_FILE_PART: usize = 500;
    const FILE_CHUNK_DATA: usize = 500;

    #[test]
    fn finishes_when_the_watch_holds_no_records() {
        let mut session = after(&BOUND_PHONE_REPLIES);

        assert_eq!(
            session.handle(notified(&EMPTY_LIST)).ok(),
            Some(Progress {
                requests: vec![ask(0x05)],
                ..finished()
            })
        );
    }

    #[test]
    fn waits_past_the_upload_status_of_another_file() {
        let mut session = after(&[&BOUND_PHONE_REPLIES[..], &[&FITNESS_ID_LIST]].concat());

        assert_eq!(
            session.handle(notified(&LOG_UPLOAD_SUCCEEDED)).ok(),
            Some(requesting(vec![ask(0x21)]))
        );
    }

    /// A record of its listed length: the key, then the given fields over zeros.
    fn record(key: [u8; 9], length: usize, fields: &[(usize, &[u8])]) -> Vec<u8> {
        let mut record = key.to_vec();
        record.resize(length, 0);
        for (offset, bytes) in fields {
            record[*offset..*offset + bytes.len()].copy_from_slice(bytes);
        }
        record
    }

    /// The listed records in order: steps at 07:00 and 08:00, a night of sleep, a spot SpO2,
    /// heart rates in the day's first two 5-minute slots and an offline heart rate record the vendor cannot parse.
    fn daily_file() -> Vec<u8> {
        [
            record(
                [0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x01],
                284,
                &[(35, &[0xB0, 0x04]), (37, &[0x2C, 0x01])],
            ),
            record(
                [0xEA, 0x07, 0x0B, 0x1C, 0x17, 0x1E, 0x00, 0x01, 0x01],
                885,
                &[
                    (9, &[0xA0, 0x16, 0x0B, 0x6B]),
                    (13, &[0x10, 0x79, 0x0B, 0x6B]),
                    (35, &[0x03]),
                    (36, &[0xA0, 0x16, 0x0B, 0x6B, 0x5A, 0x00, 0x01]),
                    (43, &[0xB8, 0x2B, 0x0B, 0x6B, 0x78, 0x00, 0x02]),
                    (50, &[0xD8, 0x47, 0x0B, 0x6B, 0xD2, 0x00, 0x03]),
                ],
            ),
            record(
                [0xEA, 0x07, 0x0B, 0x1D, 0x08, 0x00, 0x00, 0x05, 0x01],
                15,
                &[(9, &[0x28, 0x8E, 0x0B, 0x6B]), (13, &[0x61, 0x00])],
            ),
            record(
                [0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x00, 0x02, 0x01],
                350,
                &[(9, &[0x48, 0x4B]), (299, &[0x05, 0x00])],
            ),
            record(
                [0xEA, 0x07, 0x0B, 0x1D, 0x09, 0x00, 0x00, 0x03, 0x01],
                20,
                &[],
            ),
        ]
        .concat()
    }

    /// A large-file header carrying the file's first part, then daily chunks with the rest.
    fn daily_file_packets(file: &[u8]) -> Vec<u8> {
        let (first, rest) = file.split_at(FIRST_FILE_PART);
        let header_data_length = (12 + first.len()) as u16;
        let mut bytes = vec![0x11, 0x11, 0x48, 0x5A, 0x20, 0x02, 0x0F];
        bytes.extend_from_slice(&header_data_length.to_le_bytes());
        bytes.extend_from_slice(&(file.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(first);
        for part in rest.chunks(FILE_CHUNK_DATA) {
            bytes.extend_from_slice(&[0x22, 0x48, 0x5A]);
            bytes.extend_from_slice(&(part.len() as u16).to_le_bytes());
            bytes.push(0x00);
            bytes.extend_from_slice(part);
        }
        bytes
    }

    fn conversation_events() -> Vec<(String, Event)> {
        let event = |label: &str, event| vec![(label.to_owned(), event)];
        let stream = [daily_file_packets(&daily_file()), UPLOAD_SUCCEEDED.to_vec()].concat();
        let reads: Vec<(String, Event)> = stream
            .chunks(SPP_READ_LENGTH)
            .map(|read| ("daily file".to_owned(), notified(read)))
            .collect();
        [
            event(
                "connected",
                Event::Connected {
                    characteristics: vec![SERIAL_STREAM],
                },
            ),
            event("written", Event::Written(SERIAL_STREAM)),
            event("protocol", notified(&PROTOCOL_1_0_0)),
            event("unbound", notified(&UNBOUND)),
            event("bind accepted", notified(&BIND_ACCEPTED)),
            event(
                "report and bind confirmed",
                notified(&[&BASIC_DATA_REPORT[..], &BIND_CONFIRMED].concat()),
            ),
            event("time set", notified(&SET_TIME_REPLY)),
            event("listed", notified(&FITNESS_ID_LIST)),
            reads,
        ]
        .concat()
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(String, Progress)>, String> {
        let mut session = ZhBerrySession::new(config());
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

    fn progress_of(label: &str) -> Vec<Progress> {
        converse()
            .unwrap_or_default()
            .into_iter()
            .filter(|(event, _)| event == label)
            .map(|(_, progress)| progress)
            .collect()
    }

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    #[test]
    fn conversation_acknowledges_a_report_then_sets_the_clock_and_lists_the_records() {
        assert_eq!(
            progress_of("report and bind confirmed"),
            vec![requesting(vec![
                ask(0x10),
                ask(0x03),
                write(&SET_TIME_AS_FRAME_4),
                write(&DAILY_ID_LIST_AS_FRAME_5),
            ])]
        );
    }

    #[test]
    fn conversation_asks_for_the_listed_records_once_the_clock_reply_is_acknowledged() {
        assert_eq!(
            [progress_of("time set"), progress_of("listed")].concat(),
            vec![
                requesting(vec![ask(0x04)]),
                requesting(vec![ask(0x05), write(&REQUEST_UPLOAD)]),
            ]
        );
    }

    #[test]
    fn conversation_acknowledges_no_file_packet_and_finishes_on_the_upload_status() {
        assert_eq!(
            progress_of("daily file")
                .into_iter()
                .map(|progress| (progress.requests.first().cloned(), progress.finished))
                .collect::<Vec<_>>(),
            vec![(None, false), (Some(ask(0x21)), true)]
        );
    }

    #[test]
    fn conversation_deletes_the_records_it_turned_into_samples_after_the_upload_status() {
        let last_requests = progress_of("daily file")
            .pop()
            .map(|progress| progress.requests[1..].to_vec());

        assert_eq!(
            last_requests,
            Some(vec![write(&DELETE_CONVERTED_AS_FRAME_7)])
        );
    }

    #[test]
    fn conversation_turns_steps_sleep_spo2_and_heart_rate_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });

        assert_eq!(
            samples,
            Ok(vec![
                sample(1_795_915_800, 1_795_919_400, Measurement::StepCount(1_200)),
                sample(1_795_919_400, 1_795_923_000, Measurement::StepCount(300)),
                sample(
                    1_795_888_800,
                    1_795_894_200,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    1_795_894_200,
                    1_795_901_400,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(
                    1_795_901_400,
                    1_795_914_000,
                    Measurement::Sleep(SleepStage::Rem)
                ),
                sample(
                    1_795_919_400,
                    1_795_919_400,
                    Measurement::OxygenSaturation { percent: 97 }
                ),
                sample(
                    1_795_890_600,
                    1_795_890_900,
                    Measurement::HeartRate { bpm: 72 }
                ),
                sample(
                    1_795_890_900,
                    1_795_891_200,
                    Measurement::HeartRate { bpm: 75 }
                ),
            ])
        );
    }
}
