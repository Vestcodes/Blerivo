use super::Error;
use super::frame::{Event as FrameEvent, FileType, Frame, Packet};
use super::history::{
    FitnessRecordId, daily_id_list_command, daily_type_list_command, decode_daily_type_list,
    decode_fitness_id_list, decode_upload_status,
};
use super::link::{Link, RING_MTU, RING_NOTIFY, RING_PROTOCOL, RING_WRITE, SERIAL_STREAM};
use super::live::LiveStream;
use super::private::{
    BindStatus, Binding, DeviceIdentity, SUPPORTED_PROTOCOL_VERSION, UserIdentity, Version,
    bind_command, bind_success_command, decode_bind_status, decode_bind_success_status,
    decode_device_identity, decode_protocol_characteristic, decode_protocol_info,
    get_protocol_command, set_user_id_command,
};
use super::sewear::set_time_command;
use super::sync::{DailyUpload, PendingKinds};
use super::token::WatchToken;
use crate::session::{
    Characteristic, Event, LiveSettings, Progress, Request, SavedState, Session, SessionError,
    UnsupportedMeasurement,
};
use crate::time::{LocalDateTime, UnixSeconds, UtcOffset};

const SERIAL_PORT_UUID: u16 = 0x1101;
const RING_PROTOCOL_UUID: u16 = 0x0050;
const RING_NOTIFY_UUID: u16 = 0x005E;
const RING_WRITE_UUID: u16 = 0x005F;
const RING_CHARACTERISTICS: [(Characteristic, u16); 3] = [
    (RING_PROTOCOL, RING_PROTOCOL_UUID),
    (RING_NOTIFY, RING_NOTIFY_UUID),
    (RING_WRITE, RING_WRITE_UUID),
];

/// How the phone reaches the watch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transport {
    /// Bluetooth Classic SPP, Android only; the user-id step names the phone.
    SerialPort {
        /// The phone model (`Build.MODEL`); the vendor strips its whitespace.
        phone_name: String,
        /// The Android version (`Build.VERSION.RELEASE`).
        system_version: String,
    },
    /// Berry-Ring over GATT service 6666; the user-id step sends the token alone.
    Ring,
}

impl Transport {
    fn link(&self) -> Link {
        match self {
            Transport::SerialPort { .. } => Link::serial(),
            Transport::Ring => Link::ring(),
        }
    }

    fn identity(&self, token: &WatchToken) -> UserIdentity {
        let (phone_name, system_version) = match self {
            Transport::SerialPort {
                phone_name,
                system_version,
            } => (phone_name.clone(), system_version.clone()),
            Transport::Ring => (String::new(), String::new()),
        };
        UserIdentity {
            token: token.as_str().to_owned(),
            phone_name,
            system_version,
        }
    }
}

/// What the phone knows before it connects; the watch lists every record it holds, so there is no depth to ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, sent with the time and used to place the daily records.
    pub offset: UtcOffset,
    /// The token saved after the last bind (`WatchToken::from_saved_state`), or a new one for a first bind.
    pub token: WatchToken,
    pub transport: Transport,
}

impl SessionConfig {
    fn now_instant(&self) -> Result<UnixSeconds, Error> {
        self.now.instant(self.offset).ok_or(Error::ClockOutOfRange)
    }
}

/// One ZH Berry sync. Over SPP the socket is characteristic 1101/1101: `Connected` when it opens, writes as bytes,
/// reads as `Notified`. Berry-Ring sends the same frames over GATT and lists its records one kind at a time.
/// A live session sets the clock, then streams one measurement instead.
pub struct ZhBerrySession {
    config: SessionConfig,
    live: Option<LiveStream>,
    link: Link,
    step: Step,
    bound: bool,
}

enum Step {
    AwaitingConnection,
    CheckingProtocol,
    ReadingRingProtocol,
    ExchangingMtu,
    Identifying,
    /// The wearer may have to confirm on the watch, so the app's timeout must leave them time.
    Binding,
    ConfirmingBind,
    CountingKinds,
    ListingRecords(PendingKinds),
    Uploading(DailyUpload, PendingKinds),
    Streaming(LiveStream),
    /// Waits for the watch to acknowledge the stop frame with this serial.
    Closing {
        stop_serial: u8,
    },
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl ZhBerrySession {
    pub fn new(config: SessionConfig) -> Self {
        ZhBerrySession {
            link: config.transport.link(),
            config,
            live: None,
            step: Step::AwaitingConnection,
            bound: false,
        }
    }

    /// Streams today's steps or the ECG until stopped.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let stream = LiveStream::new(live, config.offset)?;
        Ok(ZhBerrySession {
            live: Some(stream),
            ..Self::new(config)
        })
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingConnection, Event::Connected { characteristics }) => {
                self.connect(&characteristics)
            }
            (
                Step::ReadingRingProtocol,
                Event::Read {
                    characteristic: RING_PROTOCOL,
                    value,
                },
            ) => self.ring_protocol_read(&value),
            (Step::ExchangingMtu, Event::MtuChanged { mtu }) => {
                self.link.adopt_mtu(mtu);
                self.identify()
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if characteristic == self.link.inlet() => self.receive(step, &value),
            (step, _) => unchanged(step),
        }
    }

    fn connect(&mut self, characteristics: &[Characteristic]) -> Advance {
        match self.config.transport {
            Transport::SerialPort { .. } => self.open_serial_port(characteristics),
            Transport::Ring => open_ring(characteristics),
        }
    }

    /// The first command on a new socket asks for the protocol version.
    fn open_serial_port(&mut self, characteristics: &[Characteristic]) -> Advance {
        require(characteristics, SERIAL_STREAM, SERIAL_PORT_UUID)?;
        let requests = self.link.send_private(&get_protocol_command())?;
        Ok((Step::CheckingProtocol, requesting(requests)))
    }

    /// The ring then takes notifications on 005E and the vendor's MTU.
    fn ring_protocol_read(&mut self, value: &[u8]) -> Advance {
        require_supported(decode_protocol_characteristic(value)?)?;
        let requests = vec![
            Request::Subscribe(RING_NOTIFY),
            Request::RequestMtu { mtu: RING_MTU },
        ];
        Ok((Step::ExchangingMtu, requesting(requests)))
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
                Ok((step, preceded_by(ask, progress)))
            }
            (Step::Uploading(mut upload, pending), Packet::FileHeader(header)) => {
                upload.start(header);
                unchanged(Step::Uploading(upload, pending))
            }
            (Step::Uploading(mut upload, pending), Packet::FileChunk(chunk)) => {
                upload.append(&chunk)?;
                unchanged(Step::Uploading(upload, pending))
            }
            (Step::Closing { stop_serial }, Packet::Ask(ask)) if ask.serial == stop_serial => {
                Ok((Step::Finished, finished()))
            }
            (step, _) => unchanged(step),
        }
    }

    fn take_frame(&mut self, step: Step, frame: &Frame) -> Advance {
        let data = &frame.data;
        match (step, frame.event) {
            (Step::CheckingProtocol, FrameEvent::Private) => {
                match expected(decode_protocol_info(data))? {
                    Some(info) => {
                        require_supported(info.protocol_version)?;
                        self.identify()
                    }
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
            (Step::CountingKinds, FrameEvent::Protobuf) => {
                match expected(decode_daily_type_list(data))? {
                    Some(counts) => self.list_next(PendingKinds::counted(counts)),
                    None => unchanged(Step::CountingKinds),
                }
            }
            (Step::ListingRecords(pending), FrameEvent::Protobuf) => {
                match expected(decode_fitness_id_list(data))? {
                    Some(ids) => self.listed(ids, pending),
                    None => unchanged(Step::ListingRecords(pending)),
                }
            }
            (Step::Uploading(upload, pending), FrameEvent::Protobuf) => {
                self.take_upload_status(upload, pending, data)
            }
            (Step::Streaming(stream), FrameEvent::Protobuf) => Self::streamed(stream, data),
            (step, _) => unchanged(step),
        }
    }

    fn identify(&mut self) -> Advance {
        let identity = self.config.transport.identity(&self.config.token);
        let requests = self.link.send_private(&set_user_id_command(&identity)?)?;
        Ok((Step::Identifying, requesting(requests)))
    }

    fn identified(&mut self, identity: DeviceIdentity) -> Advance {
        match identity.binding {
            Binding::BoundToThisUser => self.bound(),
            Binding::BoundToAnotherUser => Err(Error::BoundToAnotherPhone.into()),
            Binding::Unbound => {
                let requests = self.link.send_private(&bind_command())?;
                Ok((Step::Binding, requesting(requests)))
            }
        }
    }

    fn bind_answered(&mut self, status: BindStatus) -> Advance {
        match status {
            BindStatus::Accepted => {
                let requests = self.link.send_private(&bind_success_command())?;
                Ok((Step::ConfirmingBind, requesting(requests)))
            }
            BindStatus::Refused { code } => Err(Error::BindRefused { code }.into()),
        }
    }

    /// The vendor app treats any answer to the bind confirmation as bound and keeps the token.
    fn bound(&mut self) -> Advance {
        self.bound = true;
        let set_time = set_time_command(self.config.now_instant()?, self.config.offset);
        let mut requests = self.link.send_sewear(&set_time)?;
        if let Some(stream) = self.live.take() {
            requests.extend(self.link.send_sewear(&stream.start_command())?);
            return Ok((Step::Streaming(stream), requesting(requests)));
        }
        let step = match self.config.transport {
            Transport::SerialPort { .. } => {
                requests.extend(self.link.send_sewear(&daily_id_list_command())?);
                Step::ListingRecords(PendingKinds::default())
            }
            Transport::Ring => {
                requests.extend(self.link.send_sewear(&daily_type_list_command())?);
                Step::CountingKinds
            }
        };
        Ok((step, requesting(requests)))
    }

    /// The watch ends an ECG by itself and the stop would toggle a new one on, so the session ends without it.
    fn streamed(mut stream: LiveStream, sewear: &[u8]) -> Advance {
        let taken = stream.take(sewear)?;
        let progress = Progress {
            samples: taken.samples,
            ecg_recordings: taken.ecg_recordings,
            finished: taken.is_ended,
            ..Progress::default()
        };
        let step = if taken.is_ended {
            Step::Finished
        } else {
            Step::Streaming(stream)
        };
        Ok((step, progress))
    }

    /// Nothing is asked for a list without records: the facts do not say how the watch takes an empty request.
    fn listed(&mut self, ids: Vec<FitnessRecordId>, pending: PendingKinds) -> Advance {
        if ids.is_empty() {
            return self.list_next(pending);
        }
        let upload = DailyUpload::new(ids);
        let requests = self.link.send_sewear(&upload.request())?;
        Ok((Step::Uploading(upload, pending), requesting(requests)))
    }

    /// The ring lists its next kind; the sync ends once none is left.
    fn list_next(&mut self, pending: PendingKinds) -> Advance {
        match pending.next() {
            Some((command, rest)) => {
                let requests = self.link.send_sewear(&command)?;
                Ok((Step::ListingRecords(rest), requesting(requests)))
            }
            None => Ok((Step::Finished, finished())),
        }
    }

    /// As the vendor does, the parsed records are deleted with 11/139 and the next kind listed, without waiting for a reply.
    fn take_upload_status(
        &mut self,
        upload: DailyUpload,
        pending: PendingKinds,
        sewear: &[u8],
    ) -> Advance {
        match expected(decode_upload_status(sewear))? {
            Some(status) if status.file_type == FileType::Daily => {
                let uploaded = upload.finish(status.outcome, self.config.offset)?;
                let delete = match uploaded.delete_command() {
                    Some(command) => self.link.send_sewear(&command)?,
                    None => Vec::new(),
                };
                let (step, next) = self.list_next(pending)?;
                let progress = Progress {
                    samples: uploaded.samples,
                    ..preceded_by(delete, next)
                };
                Ok((step, progress))
            }
            _ => unchanged(Step::Uploading(upload, pending)),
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

    /// A live measurement closes once the watch acknowledges the stop; anything else ends at once.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Streaming(stream) = std::mem::replace(&mut self.step, Step::Finished) else {
            return Ok(finished());
        };
        let requests = self.link.send_sewear(&stream.stop_command())?;
        self.step = Step::Closing {
            stop_serial: self.link.last_serial(),
        };
        Ok(requesting(requests))
    }
}

/// The ring's protocol version comes from a characteristic read, not a command.
fn open_ring(characteristics: &[Characteristic]) -> Advance {
    for (characteristic, uuid) in RING_CHARACTERISTICS {
        require(characteristics, characteristic, uuid)?;
    }
    Ok((
        Step::ReadingRingProtocol,
        requesting(vec![Request::Read(RING_PROTOCOL)]),
    ))
}

fn require(
    characteristics: &[Characteristic],
    required: Characteristic,
    uuid: u16,
) -> Result<(), Error> {
    characteristics
        .contains(&required)
        .then_some(())
        .ok_or(Error::MissingCharacteristic { uuid })
}

/// The vendor app disconnects from any protocol but 1.0.0.
fn require_supported(version: Version) -> Result<(), Error> {
    match version {
        SUPPORTED_PROTOCOL_VERSION => Ok(()),
        version => Err(Error::UnsupportedProtocol { version }),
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

fn preceded_by(requests: Vec<Request>, progress: Progress) -> Progress {
    Progress {
        requests: requests.into_iter().chain(progress.requests).collect(),
        ..progress
    }
}

fn merged(mut first: Progress, second: Progress) -> Progress {
    first.requests.extend(second.requests);
    first.samples.extend(second.samples);
    first.ecg_recordings.extend(second.ecg_recordings);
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
    use crate::readings::{EcgRecording, Measurement, Sample, SleepStage};
    use crate::session::LiveMeasurement;
    use crate::time::UnixSeconds;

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
            transport: Transport::SerialPort {
                phone_name: "Pixel 9".into(),
                system_version: "15".into(),
            },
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
                &[
                    (35, &[0xB0, 0x04]),
                    (37, &[0x2C, 0x01]),
                    (83, &[0x52, 0x03]),
                    (85, &[0xF0, 0x00]),
                    (131, &[0x3C, 0x00]),
                    (133, &[0x14, 0x00]),
                ],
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
                    (881, &[0x00, 0x00, 0x68, 0x41]),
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
                &[(9, &[0x48, 0x4B]), (299, &[0x05, 0x00]), (301, &[58])],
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
        let (first, rest) = file.split_at(FIRST_FILE_PART.min(file.len()));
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
    fn conversation_turns_every_listed_record_into_samples() {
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
                    1_795_915_800,
                    1_795_919_400,
                    Measurement::Distance { meters: 850 }
                ),
                sample(
                    1_795_919_400,
                    1_795_923_000,
                    Measurement::Distance { meters: 240 }
                ),
                sample(
                    1_795_915_800,
                    1_795_919_400,
                    Measurement::ActiveEnergy { joules: 251_040 }
                ),
                sample(
                    1_795_919_400,
                    1_795_923_000,
                    Measurement::ActiveEnergy { joules: 83_680 }
                ),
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
                    1_795_888_800,
                    1_795_914_000,
                    Measurement::RespiratoryRate {
                        breaths_per_minute: 15
                    }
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
                sample(
                    1_795_890_600,
                    1_795_977_000,
                    Measurement::RestingHeartRate { bpm: 58 }
                ),
            ])
        );
    }

    /// Private 2 with the token, the separator and an empty phone name and version.
    const RING_SET_USER_ID: [u8; 23] = [
        0x66, 0x66, 0x48, 0x5A, 0x00, 0x03, 0x02, 0x0E, 0x00, 0x02, 0x00, 0x0A, 0x00, 0x06, 0x61,
        0x31, 0x62, 0x32, 0x63, 0x33, 0xBB, 0x00, 0x00,
    ];
    const RING_SET_TIME_AS_FRAME_1: [u8; 25] = [
        0x66, 0x66, 0x48, 0x5A, 0x01, 0x01, 0x03, 0x10, 0x00, 0x08, 0x03, 0x10, 0x00, 0x32, 0x0A,
        0x0A, 0x08, 0x08, 0xC8, 0xD4, 0xAE, 0xD8, 0x06, 0x10, 0x2C,
    ];
    const RING_COUNT_KINDS_AS_FRAME_2: [u8; 21] = [
        0x66, 0x66, 0x48, 0x5A, 0x02, 0x01, 0x03, 0x0C, 0x00, 0x08, 0x0B, 0x10, 0x8F, 0x01, 0x72,
        0x05, 0xD2, 0x03, 0x02, 0x08, 0x0F,
    ];
    /// One heart rate day, no standing records and one stress day.
    const KINDS_COUNTED: [u8; 49] = [
        0x66, 0x66, 0x48, 0x5A, 0x02, 0x01, 0x03, 0x28, 0x00, 0x08, 0x0B, 0x10, 0x8F, 0x01, 0x72,
        0x21, 0x8A, 0x04, 0x1E, 0x08, 0x0F, 0x12, 0x1A, 0x0A, 0x07, 0x08, 0x02, 0x10, 0x01, 0x18,
        0xDE, 0x02, 0x0A, 0x06, 0x08, 0x0B, 0x10, 0x00, 0x18, 0x00, 0x0A, 0x07, 0x08, 0x06, 0x10,
        0x01, 0x18, 0x9C, 0x01,
    ];
    /// Only standing, with no records.
    const NO_KIND_COUNTED: [u8; 31] = [
        0x66, 0x66, 0x48, 0x5A, 0x02, 0x01, 0x03, 0x16, 0x00, 0x08, 0x0B, 0x10, 0x8F, 0x01, 0x72,
        0x0F, 0x8A, 0x04, 0x0C, 0x08, 0x0F, 0x12, 0x08, 0x0A, 0x06, 0x08, 0x0B, 0x10, 0x00, 0x18,
        0x00,
    ];
    const LIST_HEART_RATE_AS_FRAME_3: [u8; 23] = [
        0x66, 0x66, 0x48, 0x5A, 0x03, 0x01, 0x03, 0x0E, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x07, 0xD2, 0x03, 0x04, 0x08, 0x0F, 0x10, 0x02,
    ];
    const HEART_RATE_LISTED: [u8; 49] = [
        0x66, 0x66, 0x48, 0x5A, 0x03, 0x01, 0x03, 0x28, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x21, 0xDA, 0x03, 0x1E, 0x0A, 0x1C, 0x0A, 0x1A, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10, 0x02, 0x18, 0xDE, 0x02, 0x20, 0x01,
        0x28, 0xC4, 0x88, 0x01,
    ];
    const EMPTY_HEART_RATE_LIST: [u8; 19] = [
        0x66, 0x66, 0x48, 0x5A, 0x03, 0x01, 0x03, 0x0A, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x03, 0xDA, 0x03, 0x00,
    ];
    const HEART_RATE_SENT: [u8; 26] = [
        0x88, 0x88, 0x48, 0x5A, 0x21, 0x01, 0x03, 0x11, 0x00, 0x08, 0x0B, 0x10, 0x89, 0x01, 0x72,
        0x0A, 0xCA, 0x03, 0x07, 0x08, 0x0F, 0x10, 0x01, 0x18, 0xDE, 0x02,
    ];
    const DELETE_HEART_RATE_AS_FRAME_5: [u8; 51] = [
        0x66, 0x66, 0x48, 0x5A, 0x05, 0x01, 0x03, 0x2A, 0x00, 0x08, 0x0B, 0x10, 0x8B, 0x01, 0x72,
        0x23, 0xE2, 0x03, 0x20, 0x08, 0x0F, 0x12, 0x1C, 0x0A, 0x1A, 0x0A, 0x0D, 0x08, 0xEA, 0x0F,
        0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10, 0x02, 0x18, 0xDE, 0x02,
        0x20, 0x01, 0x28, 0xC4, 0x88, 0x01,
    ];
    const LIST_STRESS_AS_FRAME_6: [u8; 23] = [
        0x66, 0x66, 0x48, 0x5A, 0x06, 0x01, 0x03, 0x0E, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x07, 0xD2, 0x03, 0x04, 0x08, 0x0F, 0x10, 0x06,
    ];
    const LIST_STRESS_AS_FRAME_4: [u8; 23] = [
        0x66, 0x66, 0x48, 0x5A, 0x04, 0x01, 0x03, 0x0E, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x07, 0xD2, 0x03, 0x04, 0x08, 0x0F, 0x10, 0x06,
    ];
    const STRESS_LISTED: [u8; 49] = [
        0x66, 0x66, 0x48, 0x5A, 0x06, 0x01, 0x03, 0x28, 0x00, 0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72,
        0x21, 0xDA, 0x03, 0x1E, 0x0A, 0x1C, 0x0A, 0x1A, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10, 0x06, 0x18, 0x9C, 0x01, 0x20, 0x01,
        0x28, 0xE6, 0xCC, 0x01,
    ];
    const REQUEST_STRESS_AS_FRAME_7: [u8; 56] = [
        0x66, 0x66, 0x48, 0x5A, 0x07, 0x01, 0x03, 0x2F, 0x00, 0x08, 0x0B, 0x10, 0x88, 0x01, 0x72,
        0x28, 0xC2, 0x03, 0x25, 0x08, 0x0F, 0x10, 0x01, 0x18, 0x9C, 0x01, 0x22, 0x1C, 0x0A, 0x1A,
        0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00,
        0x10, 0x06, 0x18, 0x9C, 0x01, 0x20, 0x01, 0x28, 0xE6, 0xCC, 0x01,
    ];
    const STRESS_SENT: [u8; 26] = [
        0x88, 0x88, 0x48, 0x5A, 0x23, 0x01, 0x03, 0x11, 0x00, 0x08, 0x0B, 0x10, 0x89, 0x01, 0x72,
        0x0A, 0xCA, 0x03, 0x07, 0x08, 0x0F, 0x10, 0x01, 0x18, 0x9C, 0x01,
    ];
    const DELETE_STRESS_AS_FRAME_8: [u8; 51] = [
        0x66, 0x66, 0x48, 0x5A, 0x08, 0x01, 0x03, 0x2A, 0x00, 0x08, 0x0B, 0x10, 0x8B, 0x01, 0x72,
        0x23, 0xE2, 0x03, 0x20, 0x08, 0x0F, 0x12, 0x1C, 0x0A, 0x1A, 0x0A, 0x0D, 0x08, 0xEA, 0x0F,
        0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10, 0x06, 0x18, 0x9C, 0x01,
        0x20, 0x01, 0x28, 0xE6, 0xCC, 0x01,
    ];

    const RING_NOTIFICATION_LENGTH: usize = 514;
    const RING_CHARACTERISTICS_FOUND: [Characteristic; 3] =
        [RING_PROTOCOL, RING_NOTIFY, RING_WRITE];

    fn ring_config() -> SessionConfig {
        SessionConfig {
            transport: Transport::Ring,
            ..config()
        }
    }

    fn ring_write(value: &[u8]) -> Request {
        Request::Write {
            characteristic: RING_WRITE,
            value: value.to_vec(),
            with_response: false,
        }
    }

    fn ring_ask(serial: u8) -> Request {
        ring_write(&[0x99, 0x99, 0x48, 0x5A, serial, 0x00, 0x00, 0x00])
    }

    fn ring_notified(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: RING_NOTIFY,
            value: value.to_vec(),
        }
    }

    fn protocol_read(version: [u8; 3]) -> Event {
        Event::Read {
            characteristic: RING_PROTOCOL,
            value: [&[0x01, 0x00, 0x0D, 0x00, 0x34, 0x12][..], &version].concat(),
        }
    }

    fn ring_connected() -> Event {
        Event::Connected {
            characteristics: RING_CHARACTERISTICS_FOUND.to_vec(),
        }
    }

    /// A ring session past the 517 MTU that has heard each reply in turn.
    fn ring_after(replies: &[&[u8]]) -> ZhBerrySession {
        let mut session = ZhBerrySession::new(ring_config());
        let _ = session.handle(ring_connected());
        let _ = session.handle(protocol_read(PROTOCOL_1_0_0_ON_THE_WIRE));
        let _ = session.handle(Event::MtuChanged { mtu: RING_MTU });
        for reply in replies {
            let _ = session.handle(ring_notified(reply));
        }
        session
    }

    const PROTOCOL_1_0_0_ON_THE_WIRE: [u8; 3] = [0x00, 0x00, 0x01];

    #[test]
    fn rejects_a_ring_without_its_write_characteristic() {
        let mut session = ZhBerrySession::new(ring_config());
        let result = session.handle(Event::Connected {
            characteristics: vec![RING_PROTOCOL, RING_NOTIFY],
        });

        assert_eq!(
            error(result),
            Some(Error::MissingCharacteristic { uuid: 0x005F })
        );
    }

    #[test]
    fn reads_the_ring_protocol_characteristic_once_connected() {
        let mut session = ZhBerrySession::new(ring_config());

        assert_eq!(
            requests(session.handle(ring_connected())),
            Some(vec![Request::Read(RING_PROTOCOL)])
        );
    }

    #[test]
    fn subscribes_and_asks_for_the_mtu_once_the_ring_speaks_1_0_0() {
        let mut session = ZhBerrySession::new(ring_config());
        let _ = session.handle(ring_connected());

        assert_eq!(
            requests(session.handle(protocol_read(PROTOCOL_1_0_0_ON_THE_WIRE))),
            Some(vec![
                Request::Subscribe(RING_NOTIFY),
                Request::RequestMtu { mtu: 517 }
            ])
        );
    }

    #[test]
    fn rejects_a_ring_on_another_protocol() {
        let mut session = ZhBerrySession::new(ring_config());
        let _ = session.handle(ring_connected());

        assert_eq!(
            error(session.handle(protocol_read([0x00, 0x01, 0x01]))),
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
    fn sends_the_token_alone_in_20_byte_writes_at_the_default_mtu() {
        let mut session = ZhBerrySession::new(ring_config());
        let _ = session.handle(ring_connected());
        let _ = session.handle(protocol_read(PROTOCOL_1_0_0_ON_THE_WIRE));

        assert_eq!(
            requests(session.handle(Event::MtuChanged { mtu: 23 })),
            Some(vec![
                ring_write(&RING_SET_USER_ID[..20]),
                ring_write(&RING_SET_USER_ID[20..])
            ])
        );
    }

    #[test]
    fn sets_the_clock_then_counts_the_ring_records_of_each_kind() {
        let mut session = ring_after(&[]);

        assert_eq!(
            requests(session.handle(ring_notified(&BOUND_TO_THIS_PHONE))),
            Some(vec![
                ring_ask(0x01),
                ring_write(&RING_SET_TIME_AS_FRAME_1),
                ring_write(&RING_COUNT_KINDS_AS_FRAME_2)
            ])
        );
    }

    #[test]
    fn finishes_when_the_ring_counts_no_records() {
        let mut session = ring_after(&[&BOUND_TO_THIS_PHONE]);

        assert_eq!(
            session.handle(ring_notified(&NO_KIND_COUNTED)).ok(),
            Some(Progress {
                requests: vec![ring_ask(0x02)],
                ..finished()
            })
        );
    }

    #[test]
    fn lists_the_next_kind_when_one_lists_no_records() {
        let mut session = ring_after(&[&BOUND_TO_THIS_PHONE, &KINDS_COUNTED]);

        assert_eq!(
            requests(session.handle(ring_notified(&EMPTY_HEART_RATE_LIST))),
            Some(vec![ring_ask(0x03), ring_write(&LIST_STRESS_AS_FRAME_4)])
        );
    }

    /// The listed record, the large-file header carrying it whole, then the watch's upload status.
    fn single_record_upload(
        key: [u8; 9],
        length: usize,
        fields: &[(usize, &[u8])],
        sent: &[u8],
    ) -> Vec<u8> {
        [
            daily_file_packets(&record(key, length, fields)),
            sent.to_vec(),
        ]
        .concat()
    }

    fn ring_conversation_events() -> Vec<(String, Event)> {
        let event = |label: &str, event| vec![(label.to_owned(), event)];
        let notifications = |label: &str, stream: Vec<u8>| -> Vec<(String, Event)> {
            stream
                .chunks(RING_NOTIFICATION_LENGTH)
                .map(|value| (label.to_owned(), ring_notified(value)))
                .collect()
        };
        let heart_rate = single_record_upload(
            [0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x00, 0x02, 0x01],
            350,
            &[(9, &[0x48, 0x4B]), (299, &[0x05, 0x00]), (301, &[58])],
            &HEART_RATE_SENT,
        );
        let stress = single_record_upload(
            [0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x00, 0x06, 0x01],
            156,
            &[(9, &[0x28]), (155, &[0x0A])],
            &STRESS_SENT,
        );
        [
            event("connected", ring_connected()),
            event("protocol", protocol_read(PROTOCOL_1_0_0_ON_THE_WIRE)),
            event("subscribed", Event::Subscribed(RING_NOTIFY)),
            event("mtu", Event::MtuChanged { mtu: RING_MTU }),
            event("written", Event::Written(RING_WRITE)),
            event("bound", ring_notified(&BOUND_TO_THIS_PHONE)),
            event("time set", ring_notified(&SET_TIME_REPLY)),
            event("counted", ring_notified(&KINDS_COUNTED)),
            event("heart rate listed", ring_notified(&HEART_RATE_LISTED)),
            notifications("heart rate file", heart_rate),
            event("stress listed", ring_notified(&STRESS_LISTED)),
            notifications("stress file", stress),
        ]
        .concat()
    }

    fn ring_converse() -> Result<Vec<(String, Progress)>, String> {
        let mut session = ZhBerrySession::new(ring_config());
        ring_conversation_events()
            .into_iter()
            .map(|(label, event)| {
                session
                    .handle(event)
                    .map(|progress| (label.clone(), progress))
                    .map_err(|error| format!("{label}: {error}"))
            })
            .collect()
    }

    fn ring_progress_of(label: &str) -> Vec<Progress> {
        ring_converse()
            .unwrap_or_default()
            .into_iter()
            .filter(|(event, _)| event == label)
            .map(|(_, progress)| progress)
            .collect()
    }

    #[test]
    fn ring_conversation_sends_the_token_whole_once_the_mtu_is_517() {
        assert_eq!(
            ring_progress_of("mtu"),
            vec![requesting(vec![ring_write(&RING_SET_USER_ID)])]
        );
    }

    #[test]
    fn ring_conversation_lists_the_first_kind_with_records() {
        assert_eq!(
            ring_progress_of("counted"),
            vec![requesting(vec![
                ring_ask(0x02),
                ring_write(&LIST_HEART_RATE_AS_FRAME_3)
            ])]
        );
    }

    #[test]
    fn ring_conversation_deletes_a_kind_then_lists_the_next() {
        assert_eq!(
            ring_progress_of("heart rate file")
                .pop()
                .map(|progress| progress.requests),
            Some(vec![
                ring_ask(0x21),
                ring_write(&DELETE_HEART_RATE_AS_FRAME_5),
                ring_write(&LIST_STRESS_AS_FRAME_6)
            ])
        );
    }

    #[test]
    fn ring_conversation_deletes_the_last_kind_and_finishes() {
        assert_eq!(
            ring_progress_of("stress file")
                .pop()
                .map(|progress| (progress.requests, progress.finished)),
            Some((
                vec![ring_ask(0x23), ring_write(&DELETE_STRESS_AS_FRAME_8)],
                true
            ))
        );
    }

    #[test]
    fn ring_conversation_asks_for_the_next_kind_by_its_own_listing() {
        assert_eq!(
            ring_progress_of("stress listed"),
            vec![requesting(vec![
                ring_ask(0x06),
                ring_write(&REQUEST_STRESS_AS_FRAME_7)
            ])]
        );
    }

    #[test]
    fn ring_conversation_turns_heart_rate_resting_rate_and_stress_into_samples() {
        let samples = ring_converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });

        assert_eq!(
            samples,
            Ok(vec![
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
                sample(
                    1_795_890_600,
                    1_795_977_000,
                    Measurement::RestingHeartRate { bpm: 58 }
                ),
                sample(
                    1_795_890_600,
                    1_795_891_200,
                    Measurement::Stress { score: 40 }
                ),
            ])
        );
    }

    const BASIC_DATA_1234_STEPS: [u8; 11] = [
        0x08, 0x08, 0x10, 0x05, 0x5A, 0x05, 0x22, 0x03, 0x08, 0xD2, 0x09,
    ];
    const ECG_ANSWER_OK: [u8; 10] = [0x08, 0x05, 0x10, 0x04, 0x42, 0x04, 0x32, 0x02, 0x10, 0x00];
    const ECG_ANSWER_BUSY: [u8; 10] = [0x08, 0x05, 0x10, 0x04, 0x42, 0x04, 0x32, 0x02, 0x10, 0x01];
    const ECG_STARTED: [u8; 10] = [0x08, 0x05, 0x10, 0x05, 0x42, 0x04, 0x32, 0x02, 0x08, 0x01];
    const ECG_ENDED: [u8; 10] = [0x08, 0x05, 0x10, 0x05, 0x42, 0x04, 0x32, 0x02, 0x08, 0x03];
    const ECG_SAMPLES: [u8; 14] = [
        0x08, 0x05, 0x10, 0x06, 0x42, 0x08, 0x32, 0x06, 0x2A, 0x04, 0x01, 0x02, 0xFF, 0x38,
    ];
    const START_BASIC_DATA_AS_FRAME_3: [u8; 17] = [
        0x66, 0x66, 0x48, 0x5A, 0x03, 0x01, 0x03, 0x08, 0x00, 0x08, 0x08, 0x10, 0x04, 0x5A, 0x02,
        0x18, 0x00,
    ];
    const STOP_BASIC_DATA_AS_FRAME_4: [u8; 17] = [
        0x66, 0x66, 0x48, 0x5A, 0x04, 0x01, 0x03, 0x08, 0x00, 0x08, 0x08, 0x10, 0x04, 0x5A, 0x02,
        0x18, 0x01,
    ];
    const ECG_COMMAND_AS_FRAME_3: [u8; 13] = [
        0x66, 0x66, 0x48, 0x5A, 0x03, 0x01, 0x03, 0x04, 0x00, 0x08, 0x05, 0x10, 0x04,
    ];
    const ECG_COMMAND_AS_FRAME_4: [u8; 13] = [
        0x66, 0x66, 0x48, 0x5A, 0x04, 0x01, 0x03, 0x04, 0x00, 0x08, 0x05, 0x10, 0x04,
    ];
    const RING_ECG_COMMAND_AS_FRAME_2: [u8; 13] = [
        0x66, 0x66, 0x48, 0x5A, 0x02, 0x01, 0x03, 0x04, 0x00, 0x08, 0x05, 0x10, 0x04,
    ];
    const LOCAL_MIDNIGHT: UnixSeconds = UnixSeconds(1_795_977_000);

    fn session_clock() -> UnixSeconds {
        UnixSeconds(1_796_000_000)
    }

    /// A frame the watch starts, carrying a SEWear.
    fn watch_frame(serial: u8, sewear: &[u8]) -> Vec<u8> {
        let length = (sewear.len() as u16).to_le_bytes();
        [
            &[0x88, 0x88, 0x48, 0x5A, serial, 0x01, 0x03][..],
            &length,
            sewear,
        ]
        .concat()
    }

    fn watch_ack(serial: u8) -> Vec<u8> {
        vec![0x99, 0x99, 0x48, 0x5A, serial, 0x00, 0x00, 0x00]
    }

    fn live_settings(measurement: LiveMeasurement) -> LiveSettings {
        LiveSettings {
            measurement,
            clock: session_clock,
        }
    }

    /// A live session whose clock is set and whose measurement has started.
    fn streaming(measurement: LiveMeasurement) -> ZhBerrySession {
        let mut session = ZhBerrySession::live(config(), live_settings(measurement))
            .expect("the measurement streams");
        let _ = session.handle(Event::Connected {
            characteristics: vec![SERIAL_STREAM],
        });
        let _ = session.handle(notified(&PROTOCOL_1_0_0));
        let _ = session.handle(notified(&BOUND_TO_THIS_PHONE));
        session
    }

    fn pushed(session: &mut ZhBerrySession, sewear: &[u8]) -> Result<Progress, SessionError> {
        session.handle(notified(&watch_frame(0x10, sewear)))
    }

    fn recordings(pushes: &[&[u8]]) -> Option<Vec<EcgRecording>> {
        let mut session = streaming(LiveMeasurement::Ecg);
        let progresses = pushes
            .iter()
            .map(|push| pushed(&mut session, push))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        Some(
            progresses
                .into_iter()
                .flat_map(|progress| progress.ecg_recordings)
                .collect(),
        )
    }

    #[test]
    fn starts_the_basic_data_report_once_the_clock_is_set() {
        let mut session = ZhBerrySession::live(config(), live_settings(LiveMeasurement::Activity))
            .expect("activity streams");
        let _ = session.handle(Event::Connected {
            characteristics: vec![SERIAL_STREAM],
        });
        let _ = session.handle(notified(&PROTOCOL_1_0_0));

        assert_eq!(
            requests(session.handle(notified(&BOUND_TO_THIS_PHONE))),
            Some(vec![
                ask(0x01),
                write(&SET_TIME_AS_FRAME_2),
                write(&START_BASIC_DATA_AS_FRAME_3)
            ])
        );
    }

    #[test]
    fn requests_the_ecg_measurement_once_the_clock_is_set() {
        let mut session = ZhBerrySession::live(config(), live_settings(LiveMeasurement::Ecg))
            .expect("ecg streams");
        let _ = session.handle(Event::Connected {
            characteristics: vec![SERIAL_STREAM],
        });
        let _ = session.handle(notified(&PROTOCOL_1_0_0));

        assert_eq!(
            requests(session.handle(notified(&BOUND_TO_THIS_PHONE))),
            Some(vec![
                ask(0x01),
                write(&SET_TIME_AS_FRAME_2),
                write(&ECG_COMMAND_AS_FRAME_3)
            ])
        );
    }

    #[test]
    fn requests_the_ecg_measurement_over_the_ring() {
        let mut session = ZhBerrySession::live(ring_config(), live_settings(LiveMeasurement::Ecg))
            .expect("ecg streams");
        let _ = session.handle(ring_connected());
        let _ = session.handle(protocol_read(PROTOCOL_1_0_0_ON_THE_WIRE));
        let _ = session.handle(Event::MtuChanged { mtu: RING_MTU });

        assert_eq!(
            requests(session.handle(ring_notified(&BOUND_TO_THIS_PHONE)))
                .map(|writes| writes[2].clone()),
            Some(ring_write(&RING_ECG_COMMAND_AS_FRAME_2))
        );
    }

    #[test]
    fn spans_todays_steps_from_local_midnight_to_now() {
        let mut session = streaming(LiveMeasurement::Activity);

        assert_eq!(
            pushed(&mut session, &BASIC_DATA_1234_STEPS)
                .map(|progress| progress.samples)
                .ok(),
            Some(vec![Sample {
                start: LOCAL_MIDNIGHT,
                end: session_clock(),
                measurement: Measurement::StepCount(1234),
            }])
        );
    }

    #[test]
    fn ignores_a_basic_data_report_without_totals() {
        let mut session = streaming(LiveMeasurement::Activity);

        assert_eq!(
            pushed(&mut session, &BASIC_DATA_REPORT[9..])
                .map(|progress| progress.samples)
                .ok(),
            Some(vec![])
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_ecg_request() {
        let mut session = streaming(LiveMeasurement::Ecg);

        assert_eq!(
            error(pushed(&mut session, &ECG_ANSWER_BUSY)),
            Some(Error::EcgRefused { respond: 1 })
        );
    }

    #[test]
    fn turns_each_ecg_notification_into_a_recording_from_the_first_piece() {
        assert_eq!(
            recordings(&[&ECG_ANSWER_OK, &ECG_STARTED, &ECG_SAMPLES]),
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
        assert_eq!(recordings(&[&ECG_ANSWER_OK, &ECG_SAMPLES]), Some(vec![]));
    }

    #[test]
    fn finishes_without_a_stop_when_the_watch_ends_the_ecg() {
        let mut session = streaming(LiveMeasurement::Ecg);
        let _ = pushed(&mut session, &ECG_STARTED);
        let progress = pushed(&mut session, &ECG_ENDED);

        assert_eq!(
            progress
                .map(|progress| (progress.finished, progress.requests))
                .ok(),
            Some((true, vec![ask(0x10)]))
        );
    }

    #[test]
    fn keeps_streaming_when_a_frame_answers_another_command() {
        let mut session = streaming(LiveMeasurement::Activity);

        assert_eq!(
            pushed(&mut session, &[0x08, 0x03, 0x10, 0x00])
                .map(|progress| progress.finished)
                .ok(),
            Some(false)
        );
    }

    #[test]
    fn sends_the_basic_data_stop_once_stopped_while_streaming() {
        let mut session = streaming(LiveMeasurement::Activity);

        assert_eq!(
            requests(session.stop()),
            Some(vec![write(&STOP_BASIC_DATA_AS_FRAME_4)])
        );
    }

    #[test]
    fn sends_the_ecg_command_again_as_the_stop() {
        let mut session = streaming(LiveMeasurement::Ecg);

        assert_eq!(
            requests(session.stop()),
            Some(vec![write(&ECG_COMMAND_AS_FRAME_4)])
        );
    }

    #[test]
    fn finishes_once_the_watch_acknowledges_the_stop() {
        let mut session = streaming(LiveMeasurement::Activity);
        let _ = session.stop();

        assert_eq!(
            session
                .handle(notified(&watch_ack(0x04)))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn keeps_waiting_when_the_watch_acknowledges_an_earlier_frame() {
        let mut session = streaming(LiveMeasurement::Activity);
        let _ = session.stop();

        assert_eq!(
            session
                .handle(notified(&watch_ack(0x03)))
                .map(|progress| progress.finished)
                .ok(),
            Some(false)
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_before_streaming() {
        let mut session = ZhBerrySession::live(config(), live_settings(LiveMeasurement::Ecg))
            .expect("ecg streams");

        assert_eq!(
            session.stop().map(|progress| progress.finished).ok(),
            Some(true)
        );
    }

    #[test]
    fn refuses_a_live_measurement_it_cannot_stream() {
        let refused = ZhBerrySession::live(config(), live_settings(LiveMeasurement::HeartRate));

        assert_eq!(
            refused.err(),
            Some(UnsupportedMeasurement(LiveMeasurement::HeartRate))
        );
    }
}
