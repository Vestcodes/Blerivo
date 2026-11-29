use super::Error;
use super::bind::{BindId, BindState, bind_command, decode_bind_state, is_bind_state};
use super::clock::{WallClockSeconds, set_time_command, set_time_zone_command};
use super::device::{
    DeviceInfo, ProtocolVersion, decode_device_info, protocol_version, protocol_version_request,
};
use super::frame::{Frame, FrameAssembler};
use super::link::Link;
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError};
use crate::time::{LocalDateTime, UtcOffset};

const SHORT_UUID_SHIFT: u32 = 96;
const STEP_COUNTER: u16 = 0xFEE1;
const COMMANDS: u16 = 0xFEE2;
const REPLIES: u16 = 0xFEE3;
const ECG_SAMPLES: u16 = 0xFEE7;
const NEW_ECG_SAMPLES: u16 = 0xFEE8;
const HEART_RATE_MEASUREMENT: u16 = 0x2A37;
const MANUFACTURER_NAME: u16 = 0x2A29;
const REQUIRED_CHARACTERISTICS: [u16; 3] = [STEP_COUNTER, COMMANDS, REPLIES];
const SUBSCRIPTION_ORDER: [u16; 5] = [
    REPLIES,
    HEART_RATE_MEASUREMENT,
    ECG_SAMPLES,
    NEW_ECG_SAMPLES,
    STEP_COUNTER,
];
const SETTLE_AFTER_SUBSCRIBING_MS: u32 = 300;
const REQUESTED_MTU: u16 = 512;
const BIND_FUNCTION_BIT: u16 = 0x0800;
const UTC: UtcOffset = UtcOffset { minutes: 0 };

/// What the phone knows before it connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now; the vendor app sends its offset without daylight saving as the time zone.
    pub offset: UtcOffset,
    /// The id saved when the watch was first bound.
    pub bind_id: Option<BindId>,
    /// The function bits of the watch's FEEA advertisement, as `identify::parse_moyoung` reads them.
    pub function_bits: Option<u16>,
}

impl SessionConfig {
    /// The vendor app binds only when the watch advertises function bit 0x0800 and it holds a bind id.
    fn bind_id_to_send(&self) -> Option<BindId> {
        let watch_asks = self
            .function_bits
            .is_some_and(|bits| bits & BIND_FUNCTION_BIT != 0);
        self.bind_id.filter(|_| watch_asks)
    }

    fn wall_clock(&self) -> Result<WallClockSeconds, Error> {
        let seconds = self.now.instant(UTC).ok_or(Error::ClockOutOfRange)?;
        Ok(WallClockSeconds(i64::from(seconds.0)))
    }
}

/// A Moyoung V2 connection: identify the protocol, bind when asked and set the clock.
pub struct MoyoungSession {
    config: SessionConfig,
    replies: FrameAssembler,
    step: Step,
}

enum Step {
    AwaitingServices,
    IdentifyingProtocol(Link),
    ExchangingMtu(Link),
    Binding(Link),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl MoyoungSession {
    pub fn new(config: SessionConfig) -> Self {
        MoyoungSession {
            config,
            replies: FrameAssembler::default(),
            step: Step::AwaitingServices,
        }
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished(Vec::new()))),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                self.connect(&characteristics)
            }
            (
                Step::IdentifyingProtocol(link),
                Event::Read {
                    characteristic,
                    value,
                },
            ) if has_short_uuid(characteristic, MANUFACTURER_NAME) => {
                self.identified(link, protocol_version(&String::from_utf8_lossy(&value)))
            }
            (Step::ExchangingMtu(link), Event::MtuChanged { mtu }) => {
                self.bind_or_set_clock(link.after_mtu_exchange(mtu))
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if has_short_uuid(characteristic, REPLIES) => self.join_chunk(step, &value),
            (step, _) => unchanged(step),
        }
    }

    fn connect(&self, characteristics: &[Characteristic]) -> Advance {
        for uuid in REQUIRED_CHARACTERISTICS {
            require(characteristics, uuid)?;
        }
        let link = Link::new(require(characteristics, COMMANDS)?);
        let subscriptions = SUBSCRIPTION_ORDER
            .iter()
            .filter_map(|uuid| find(characteristics, *uuid))
            .map(Request::Subscribe);
        let settle = Request::Pause {
            milliseconds: SETTLE_AFTER_SUBSCRIBING_MS,
        };
        let protocol_string_read = find(characteristics, MANUFACTURER_NAME).map(Request::Read);
        let requests = subscriptions
            .chain([settle])
            .chain(protocol_string_read)
            .chain(link.send(protocol_version_request()))
            .collect();
        Ok((Step::IdentifyingProtocol(link), requesting(requests)))
    }

    /// The first FEE3 frame of a 0x5A 00 reply or the 2A29 read decides the version.
    fn identified(&self, link: Link, version: ProtocolVersion) -> Advance {
        match version {
            ProtocolVersion::V1 => self.bind_or_set_clock(link.without_response()),
            ProtocolVersion::V2 | ProtocolVersion::V3 => {
                let mtu_request = Request::RequestMtu { mtu: REQUESTED_MTU };
                Ok((Step::ExchangingMtu(link), requesting(vec![mtu_request])))
            }
        }
    }

    fn bind_or_set_clock(&self, link: Link) -> Advance {
        match self.config.bind_id_to_send() {
            Some(id) => Ok((Step::Binding(link), requesting(link.send(bind_command(id))))),
            None => self.set_clock(link),
        }
    }

    fn set_clock(&self, link: Link) -> Advance {
        let mut requests = link.send(set_time_command(self.config.wall_clock()?)?);
        requests.extend(link.send(set_time_zone_command(self.config.offset)));
        Ok((Step::Finished, finished(requests)))
    }

    /// A chunk that does not complete a frame, or cannot start one, is nothing a step waits for.
    fn join_chunk(&mut self, step: Step, chunk: &[u8]) -> Advance {
        match self.replies.push(chunk) {
            Ok(Some(frame)) => self.take_frame(step, &frame),
            Ok(None) | Err(_) => unchanged(step),
        }
    }

    fn take_frame(&mut self, step: Step, frame: &Frame) -> Advance {
        match step {
            Step::IdentifyingProtocol(link) if frame.answers(&protocol_version_request()) => {
                self.identified_by_reply(link, frame)
            }
            Step::Binding(link) if is_bind_state(frame) => {
                self.bound(link, decode_bind_state(&frame.payload)?)
            }
            step => unchanged(step),
        }
    }

    fn identified_by_reply(&self, link: Link, frame: &Frame) -> Advance {
        match decode_device_info(&frame.payload)? {
            DeviceInfo::ProtocolString(text) => self.identified(link, protocol_version(&text)),
            _ => unchanged(Step::IdentifyingProtocol(link)),
        }
    }

    /// The vendor app takes no action on a bind state it does not know.
    fn bound(&self, link: Link, state: BindState) -> Advance {
        match state {
            BindState::Bound => self.set_clock(link),
            BindState::Refused => Err(Error::BindRefused.into()),
            BindState::Unknown(_) => unchanged(Step::Binding(link)),
        }
    }
}

impl Session for MoyoungSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// The vendor SDK finds characteristics by their 16-bit part, whatever base the rest of the UUID has.
fn has_short_uuid(characteristic: Characteristic, short_uuid: u16) -> bool {
    characteristic.uuid.0 >> SHORT_UUID_SHIFT == u128::from(short_uuid)
}

fn find(characteristics: &[Characteristic], short_uuid: u16) -> Option<Characteristic> {
    characteristics
        .iter()
        .copied()
        .find(|characteristic| has_short_uuid(*characteristic, short_uuid))
}

fn require(characteristics: &[Characteristic], short_uuid: u16) -> Result<Characteristic, Error> {
    find(characteristics, short_uuid).ok_or(Error::MissingCharacteristic { uuid: short_uuid })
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

fn finished(requests: Vec<Request>) -> Progress {
    Progress {
        requests,
        finished: true,
        ..Progress::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Uuid;

    const DATA_SERVICE: Uuid = Uuid::short(0xFEEA);
    const FEE1: Characteristic = data_characteristic(0xFEE1);
    const FEE2: Characteristic = data_characteristic(0xFEE2);
    const FEE3: Characteristic = data_characteristic(0xFEE3);
    const FEE7: Characteristic = data_characteristic(0xFEE7);
    const FEE8: Characteristic = data_characteristic(0xFEE8);
    const HEART_RATE: Characteristic = Characteristic {
        service: Uuid::short(0x180D),
        uuid: Uuid::short(0x2A37),
    };
    const MANUFACTURER: Characteristic = Characteristic {
        service: Uuid::short(0x180A),
        uuid: Uuid::short(0x2A29),
    };
    const PROTOCOL_VERSION_QUERY: [u8; 6] = [0xFE, 0xEA, 0x10, 0x06, 0x5A, 0x00];
    const SET_TIME_AFTER_MTU: [u8; 10] =
        [0xFE, 0xEA, 0x20, 0x0A, 0x31, 0x6B, 0x0B, 0x87, 0x20, 0x08];
    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const BINDING_WATCH: SessionConfig = SessionConfig {
        now: NOVEMBER_29_2026_10_AM,
        offset: UtcOffset { minutes: 330 },
        bind_id: None,
        function_bits: Some(0x0800),
    };

    const fn data_characteristic(short_uuid: u16) -> Characteristic {
        Characteristic {
            service: DATA_SERVICE,
            uuid: Uuid::short(short_uuid),
        }
    }

    fn with_bind_id(config: SessionConfig) -> SessionConfig {
        SessionConfig {
            bind_id: Some(BindId::from_bind_time(1_795_946_400_123)),
            ..config
        }
    }

    fn notified(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: FEE3,
            value: value.to_vec(),
        }
    }

    fn connected_session(config: SessionConfig) -> MoyoungSession {
        let mut session = MoyoungSession::new(config);
        let _ = session.handle(Event::Connected {
            characteristics: vec![FEE1, FEE2, FEE3, MANUFACTURER],
        });
        session
    }

    fn session_after_mtu(config: SessionConfig) -> (MoyoungSession, Progress) {
        let mut session = connected_session(config);
        let _ = session.handle(Event::Read {
            characteristic: MANUFACTURER,
            value: b"MOYOUNG-V2".to_vec(),
        });
        let progress = session.handle(Event::MtuChanged { mtu: 247 });
        (session, progress.unwrap_or_default())
    }

    fn first_write(progress: &Progress) -> Option<&[u8]> {
        progress.requests.iter().find_map(|request| match request {
            Request::Write { value, .. } => Some(value.as_slice()),
            _ => None,
        })
    }

    #[test]
    fn rejects_a_watch_without_the_fee2_command_characteristic() {
        let mut session = MoyoungSession::new(BINDING_WATCH);
        let result = session.handle(Event::Connected {
            characteristics: vec![FEE1, FEE3],
        });

        assert_eq!(
            result
                .err()
                .and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::MissingCharacteristic { uuid: 0xFEE2 })
        );
    }

    #[test]
    fn subscribes_in_the_vendor_order_then_reads_and_asks_the_protocol() {
        let mut session = MoyoungSession::new(BINDING_WATCH);
        let progress = session.handle(Event::Connected {
            characteristics: vec![FEE1, FEE2, FEE3, FEE7, FEE8, HEART_RATE, MANUFACTURER],
        });

        assert_eq!(
            progress.ok().map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(FEE3),
                Request::Subscribe(HEART_RATE),
                Request::Subscribe(FEE7),
                Request::Subscribe(FEE8),
                Request::Subscribe(FEE1),
                Request::Pause { milliseconds: 300 },
                Request::Read(MANUFACTURER),
                Request::Write {
                    characteristic: FEE2,
                    value: PROTOCOL_VERSION_QUERY.to_vec(),
                    with_response: true,
                },
                Request::Pause { milliseconds: 200 },
            ])
        );
    }

    #[test]
    fn skips_the_characteristics_a_watch_lacks() {
        let mut session = MoyoungSession::new(BINDING_WATCH);
        let progress = session.handle(Event::Connected {
            characteristics: vec![FEE2, FEE1, FEE3],
        });

        assert_eq!(
            progress.ok().map(|progress| progress.requests.len()),
            Some(5)
        );
    }

    #[test]
    fn finds_a_characteristic_by_its_16_bit_part_on_another_base() {
        let vendor_base_fee2 = Characteristic {
            service: DATA_SERVICE,
            uuid: Uuid(0x0000_FEE2_1212_EFDE_1523_785F_EABC_D123),
        };

        assert!(has_short_uuid(vendor_base_fee2, 0xFEE2));
    }

    #[test]
    fn asks_for_a_512_byte_mtu_once_2a29_names_v2() {
        let mut session = connected_session(BINDING_WATCH);
        let progress = session.handle(Event::Read {
            characteristic: MANUFACTURER,
            value: b"MOYOUNG-V2".to_vec(),
        });

        assert_eq!(
            progress.ok().map(|progress| progress.requests),
            Some(vec![Request::RequestMtu { mtu: 512 }])
        );
    }

    #[test]
    fn takes_the_version_from_the_0x5a_reply_when_2a29_is_missing() {
        let mut session = MoyoungSession::new(BINDING_WATCH);
        let _ = session.handle(Event::Connected {
            characteristics: vec![FEE1, FEE2, FEE3],
        });
        let mut reply = vec![0xFE, 0xEA, 0x10, 0x10, 0x5A, 0x00];
        reply.extend_from_slice(b"MOYOUNG-V3");

        assert_eq!(
            session
                .handle(notified(&reply))
                .ok()
                .map(|progress| progress.requests),
            Some(vec![Request::RequestMtu { mtu: 512 }])
        );
    }

    #[test]
    fn writes_without_response_and_skips_the_mtu_on_v1() {
        let mut session = connected_session(BINDING_WATCH);
        let progress = session.handle(Event::Read {
            characteristic: MANUFACTURER,
            value: b"MOYOUNG".to_vec(),
        });

        assert!(matches!(
            progress.map(|progress| progress.requests[0].clone()),
            Ok(Request::Write {
                with_response: false,
                ..
            })
        ));
    }

    #[test]
    fn binds_with_the_stored_id_when_the_watch_asks() {
        let (_, progress) = session_after_mtu(with_bind_id(BINDING_WATCH));

        assert_eq!(
            first_write(&progress),
            Some(
                [
                    0xFE, 0xEA, 0x20, 0x0C, 0x77, 0x04, 0x01, 0xA2, 0x26, 0xBF, 0x49, 0x7B
                ]
                .as_slice()
            )
        );
    }

    #[test]
    fn sets_the_clock_without_binding_when_no_id_is_stored() {
        let (_, progress) = session_after_mtu(BINDING_WATCH);

        assert_eq!(first_write(&progress), Some(SET_TIME_AFTER_MTU.as_slice()));
    }

    #[test]
    fn sets_the_clock_without_binding_when_the_watch_does_not_ask() {
        let config = SessionConfig {
            function_bits: Some(0x0400),
            ..with_bind_id(BINDING_WATCH)
        };
        let (_, progress) = session_after_mtu(config);

        assert_eq!(first_write(&progress), Some(SET_TIME_AFTER_MTU.as_slice()));
    }

    #[test]
    fn sets_the_clock_and_time_zone_once_bound() {
        let (mut session, _) = session_after_mtu(with_bind_id(BINDING_WATCH));
        let progress = session.handle(notified(&[0xFE, 0xEA, 0x10, 0x07, 0x87, 0x04, 0x01]));

        assert_eq!(
            progress.ok().map(|progress| progress.requests),
            Some(vec![
                Request::Write {
                    characteristic: FEE2,
                    value: SET_TIME_AFTER_MTU.to_vec(),
                    with_response: true,
                },
                Request::Pause { milliseconds: 200 },
                Request::Write {
                    characteristic: FEE2,
                    value: vec![
                        0xFE, 0xEA, 0x20, 0x0B, 0xBB, 0x07, 0x00, 0x58, 0x4D, 0x00, 0x00
                    ],
                    with_response: true,
                },
                Request::Pause { milliseconds: 200 },
            ])
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_bind() {
        let (mut session, _) = session_after_mtu(with_bind_id(BINDING_WATCH));
        let result = session.handle(notified(&[0xFE, 0xEA, 0x10, 0x07, 0x87, 0x04, 0x00]));

        assert_eq!(
            result
                .err()
                .and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::BindRefused)
        );
    }

    #[test]
    fn ignores_a_stray_chunk_while_waiting_for_the_bind() {
        let (mut session, _) = session_after_mtu(with_bind_id(BINDING_WATCH));

        assert_eq!(
            session.handle(notified(&[0x01, 0x02])).ok(),
            Some(Progress::default())
        );
    }
}
