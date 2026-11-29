use super::link::{Link, carries_replies, subscriptions};
use super::{
    BindOutcome, DeviceInfo, Error, FeatureCode, FunctionTable, ShortFrame, bind_request,
    decode_bind_result, decode_device_info, decode_short_frame, device_info_request,
    extended_function_table_request, function_table_request, set_time_request, set_v3_time_request,
};
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError};
use crate::time::{LocalDateTime, UtcOffset};

const REQUESTED_MTU: u16 = 247;
/// Older firmware leaves the protocol version out of 02 01, so it counts as below every version threshold.
const UNREPORTED_PROTOCOL_VERSION: u16 = 0;

/// What the phone knows before it connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now; V3 watches take it with the clock, where the vendor sends it without daylight saving.
    pub offset: UtcOffset,
}

/// One TouchGui sync: exchange the MTU, read the device info and feature table, bind, then set the clock.
pub struct TouchGuiSession {
    config: SessionConfig,
    step: Step,
}

enum Step {
    AwaitingServices,
    ExchangingMtu(Link),
    ReadingDeviceInfo(Link),
    ReadingFunctionTable(Link, DeviceInfo),
    ReadingExtendedTable(Link, DeviceInfo),
    Binding(Link, DeviceInfo),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl TouchGuiSession {
    pub fn new(config: SessionConfig) -> Self {
        TouchGuiSession {
            config,
            step: Step::AwaitingServices,
        }
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished(Vec::new()))),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                connect(&characteristics)
            }
            (Step::ExchangingMtu(link), Event::MtuChanged { .. }) => {
                sending(Step::ReadingDeviceInfo(link), link, device_info_request())
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if carries_replies(characteristic) => self.receive(step, &value),
            (step, _) => unchanged(step),
        }
    }

    /// A notification too short to be a frame is nothing a step waits for.
    fn receive(&self, step: Step, notification: &[u8]) -> Advance {
        match decode_short_frame(notification) {
            Ok(frame) => self.take_handshake_reply(step, &frame),
            Err(_) => unchanged(step),
        }
    }

    fn take_handshake_reply(&self, step: Step, frame: &ShortFrame) -> Advance {
        match step {
            Step::ReadingDeviceInfo(link) if frame.answers(&device_info_request()) => {
                read_function_table(link, decode_device_info(&frame.payload)?)
            }
            Step::ReadingFunctionTable(link, info)
                if frame.answers(&function_table_request(&info)) =>
            {
                read_extended_table_or_bind(link, info, FunctionTable::from(frame.clone()))
            }
            Step::ReadingExtendedTable(link, info)
                if frame.answers(&extended_function_table_request()) =>
            {
                bind(link, info)
            }
            Step::Binding(link, info) if frame.answers(&bind_request()) => {
                self.bound(link, info, decode_bind_result(&frame.payload)?.outcome)
            }
            step => unchanged(step),
        }
    }

    /// NoiseFit reports any result but 0 as a failed connect and disconnects.
    fn bound(&self, link: Link, info: DeviceInfo, outcome: BindOutcome) -> Advance {
        match outcome {
            BindOutcome::Accepted => self.set_clock(link, info),
            BindOutcome::Refused { code } => Err(Error::BindRefused { code }.into()),
        }
    }

    fn set_clock(&self, link: Link, info: DeviceInfo) -> Advance {
        let requests = vec![link.send(self.set_time(&info))];
        Ok((Step::Finished, finished(requests)))
    }

    fn set_time(&self, info: &DeviceInfo) -> Vec<u8> {
        if info.uses_v3_protocol() {
            let version = info.protocol_version.unwrap_or(UNREPORTED_PROTOCOL_VERSION);
            set_v3_time_request(self.config.now, self.config.offset, version)
        } else {
            set_time_request(self.config.now)
        }
    }
}

impl Session for TouchGuiSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// Notifications first, then the MTU; the link is ready once the MTU is known.
fn connect(characteristics: &[Characteristic]) -> Advance {
    let link = Link::for_watch(characteristics)?;
    let mut requests = subscriptions(characteristics);
    requests.push(Request::RequestMtu { mtu: REQUESTED_MTU });
    Ok((Step::ExchangingMtu(link), requesting(requests)))
}

fn read_function_table(link: Link, info: DeviceInfo) -> Advance {
    let request = function_table_request(&info);
    sending(Step::ReadingFunctionTable(link, info), link, request)
}

fn read_extended_table_or_bind(link: Link, info: DeviceInfo, table: FunctionTable) -> Advance {
    if table.supports(FeatureCode::EXTENDED_TABLE) {
        let request = extended_function_table_request();
        sending(Step::ReadingExtendedTable(link, info), link, request)
    } else {
        bind(link, info)
    }
}

/// NoiseFit stops in DFU mode instead of binding a watch that must update its firmware.
fn bind(link: Link, info: DeviceInfo) -> Advance {
    if info.needs_forced_update() {
        return Err(Error::FirmwareUpdateRequired.into());
    }
    sending(Step::Binding(link, info), link, bind_request())
}

fn sending(step: Step, link: Link, frame: Vec<u8>) -> Advance {
    Ok((step, requesting(vec![link.send(frame)])))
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

    const MAIN_SERVICE: Uuid = Uuid::short(0x27F0);
    const SYNC_WRITE: Characteristic = on(MAIN_SERVICE, 0x27F6);
    const COMMANDS_WRITE: Characteristic = on(MAIN_SERVICE, 0x27F1);
    const NOTIFY: Characteristic = on(MAIN_SERVICE, 0x27F2);
    const LOG_STREAM: Characteristic = on(Uuid::short(0x2760), 0x2762);
    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const CONFIG: SessionConfig = SessionConfig {
        now: NOVEMBER_29_2026_10_AM,
        offset: UtcOffset { minutes: 330 },
    };
    const V3_DEVICE_INFO: [u8; 17] = [
        0x02, 0x01, 0x00, 0x02, 0x05, 0x00, 0x00, 0x50, 0x01, 0x00, 0x01, 0x00, 0x02, 0x00, 0x13,
        0x03, 0x00,
    ];
    const OLDER_DEVICE_INFO: [u8; 17] = [
        0x02, 0x01, 0x00, 0x02, 0x05, 0x00, 0x00, 0x50, 0x01, 0x00, 0x01, 0x00, 0x02, 0x00, 0x05,
        0x01, 0x00,
    ];
    const FUNCTION_TABLE_V2: [u8; 10] =
        [0x02, 0x09, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    const BIND: [u8; 6] = [0x04, 0x01, 0xF3, 0x00, 0x00, 0x00];
    const BIND_ACCEPTED: [u8; 4] = [0x04, 0x01, 0x00, 0x00];
    const SET_V3_TIME: [u8; 16] = [
        0x03, 0x01, 0xEA, 0x07, 0x0B, 0x1D, 0x0A, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x4A,
        0x01,
    ];

    const fn on(service: Uuid, uuid: u16) -> Characteristic {
        Characteristic {
            service,
            uuid: Uuid::short(uuid),
        }
    }

    fn notified(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: NOTIFY,
            value: value.to_vec(),
        }
    }

    fn write(characteristic: Characteristic, value: &[u8]) -> Request {
        Request::Write {
            characteristic,
            value: value.to_vec(),
            with_response: false,
        }
    }

    fn command(value: &[u8]) -> Request {
        write(COMMANDS_WRITE, value)
    }

    fn session_reading_device_info() -> TouchGuiSession {
        let mut session = TouchGuiSession::new(CONFIG);
        let _ = session.handle(Event::Connected {
            characteristics: vec![SYNC_WRITE, COMMANDS_WRITE, NOTIFY],
        });
        let _ = session.handle(Event::MtuChanged { mtu: 247 });
        session
    }

    fn requests_after(session: &mut TouchGuiSession, event: Event) -> Option<Vec<Request>> {
        session.handle(event).ok().map(|progress| progress.requests)
    }

    fn error_after(session: &mut TouchGuiSession, event: Event) -> Option<Error> {
        session
            .handle(event)
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    fn session_binding(device_info: &[u8]) -> TouchGuiSession {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(device_info));
        let _ = session.handle(notified(&FUNCTION_TABLE_V2));
        session
    }

    #[test]
    fn rejects_a_watch_without_its_write_characteristics() {
        let mut session = TouchGuiSession::new(CONFIG);

        assert_eq!(
            error_after(
                &mut session,
                Event::Connected {
                    characteristics: vec![SYNC_WRITE, NOTIFY],
                }
            ),
            Some(Error::MissingCharacteristic { uuid: 0x27F1 })
        );
    }

    #[test]
    fn subscribes_then_asks_for_a_247_byte_mtu() {
        let mut session = TouchGuiSession::new(CONFIG);
        let connected = Event::Connected {
            characteristics: vec![SYNC_WRITE, COMMANDS_WRITE, NOTIFY, LOG_STREAM],
        };

        assert_eq!(
            requests_after(&mut session, connected),
            Some(vec![
                Request::Subscribe(NOTIFY),
                Request::Subscribe(LOG_STREAM),
                Request::RequestMtu { mtu: 247 },
            ])
        );
    }

    #[test]
    fn reads_the_device_info_once_the_mtu_is_known() {
        let mut session = TouchGuiSession::new(CONFIG);
        let _ = session.handle(Event::Connected {
            characteristics: vec![SYNC_WRITE, COMMANDS_WRITE, NOTIFY],
        });

        assert_eq!(
            requests_after(&mut session, Event::MtuChanged { mtu: 247 }),
            Some(vec![command(&[0x02, 0x01])])
        );
    }

    #[test]
    fn reads_the_02_09_table_from_protocol_version_777() {
        let mut session = session_reading_device_info();

        assert_eq!(
            requests_after(&mut session, notified(&V3_DEVICE_INFO)),
            Some(vec![command(&[0x02, 0x09])])
        );
    }

    #[test]
    fn reads_the_02_07_table_when_02_02_asks_for_it() {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&OLDER_DEVICE_INFO));
        let extended_bit_set = [0x02, 0x02, 0x00, 0x00, 0x00, 0x40];

        assert_eq!(
            requests_after(&mut session, notified(&extended_bit_set)),
            Some(vec![command(&[0x02, 0x07])])
        );
    }

    #[test]
    fn binds_after_a_02_02_table_without_the_extended_bit() {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&OLDER_DEVICE_INFO));

        assert_eq!(
            requests_after(
                &mut session,
                notified(&[0x02, 0x02, 0x00, 0x00, 0x00, 0x00])
            ),
            Some(vec![command(&BIND)])
        );
    }

    #[test]
    fn binds_after_the_02_07_table() {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&OLDER_DEVICE_INFO));
        let _ = session.handle(notified(&[0x02, 0x02, 0x00, 0x00, 0x00, 0x40]));

        assert_eq!(
            requests_after(&mut session, notified(&[0x02, 0x07, 0x00, 0x00])),
            Some(vec![command(&BIND)])
        );
    }

    #[test]
    fn fails_instead_of_binding_a_watch_that_must_update_its_firmware() {
        let mut in_update_mode = V3_DEVICE_INFO;
        in_update_mode[5] = 0x01;
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&in_update_mode));

        assert_eq!(
            error_after(&mut session, notified(&FUNCTION_TABLE_V2)),
            Some(Error::FirmwareUpdateRequired)
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_bind() {
        let mut session = session_binding(&V3_DEVICE_INFO);

        assert_eq!(
            error_after(&mut session, notified(&[0x04, 0x01, 0x02, 0x00])),
            Some(Error::BindRefused { code: 2 })
        );
    }

    #[test]
    fn sets_the_clock_with_the_zone_on_a_v3_watch_once_bound() {
        let mut session = session_binding(&V3_DEVICE_INFO);

        assert_eq!(
            requests_after(&mut session, notified(&BIND_ACCEPTED)),
            Some(vec![command(&SET_V3_TIME)])
        );
    }

    #[test]
    fn sets_the_clock_without_a_zone_on_an_older_watch() {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&OLDER_DEVICE_INFO));
        let _ = session.handle(notified(&[0x02, 0x02, 0x00, 0x00, 0x00, 0x00]));
        let mut without_zone = SET_V3_TIME;
        without_zone[14..].fill(0x00);

        assert_eq!(
            requests_after(&mut session, notified(&BIND_ACCEPTED)),
            Some(vec![command(&without_zone)])
        );
    }

    #[test]
    fn ignores_the_log_stream() {
        let mut session = session_reading_device_info();
        let on_log_stream = Event::Notified {
            characteristic: LOG_STREAM,
            value: V3_DEVICE_INFO.to_vec(),
        };

        assert_eq!(
            session.handle(on_log_stream).ok(),
            Some(Progress::default())
        );
    }

    #[test]
    fn ignores_a_frame_the_step_does_not_wait_for() {
        let mut session = session_reading_device_info();

        assert_eq!(
            session.handle(notified(&BIND_ACCEPTED)).ok(),
            Some(Progress::default())
        );
    }
}
