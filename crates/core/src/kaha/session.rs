use super::Error;
use super::frame::{Frame, FrameReceiver};
use super::system::{
    check_ack, get_device_time_command, is_clock_ack, is_device_time, is_phone_type_ack,
    set_device_time_command, set_phone_type_command,
};
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError, Uuid};
use crate::time::{LocalDateTime, UtcOffset};

const UART_WRITE: Uuid = Uuid(0x6E40_0002_B5A3_F393_E0A9_E50E_24DC_CA9E);
const UART_NOTIFY: Uuid = Uuid(0x6E40_0003_B5A3_F393_E0A9_E50E_24DC_CA9E);
const REQUESTED_MTU: u16 = 185;
const WAIT_BEFORE_CLOCK_READ_MS: u32 = 1_000;
const WAIT_BEFORE_CLOCK_SET_MS: u32 = 500;

/// Whether the watch type takes the phone-type command after the clock; the facts do not list which types do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneTypeCommand {
    Supported,
    Unsupported,
}

/// What the phone knows before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, which the watch takes with the clock.
    pub offset: UtcOffset,
    pub phone_type_command: PhoneTypeCommand,
}

/// One KaHa sync: exchange the MTU, read and set the clock, then announce the phone.
pub struct KahaSession {
    config: SessionConfig,
    replies: FrameReceiver,
    step: Step,
}

enum Step {
    AwaitingServices,
    ExchangingMtu(Link),
    ReadingClock(Link),
    SettingClock(Link),
    AnnouncingPhoneType,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl KahaSession {
    pub fn new(config: SessionConfig) -> Self {
        KahaSession {
            config,
            replies: FrameReceiver::default(),
            step: Step::AwaitingServices,
        }
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                connect(&characteristics)
            }
            (Step::ExchangingMtu(link), Event::MtuChanged { .. }) => read_clock(link),
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if characteristic.uuid == UART_NOTIFY => self.join_packet(step, &value),
            (step, _) => unchanged(step),
        }
    }

    /// A packet that does not complete a frame, or cannot start one, is nothing a step waits for.
    fn join_packet(&mut self, step: Step, packet: &[u8]) -> Advance {
        match self.replies.push(packet) {
            Ok(Some(frame)) => self.take_frame(step, &frame),
            Ok(None) | Err(_) => unchanged(step),
        }
    }

    fn take_frame(&self, step: Step, frame: &Frame) -> Advance {
        match step {
            Step::ReadingClock(link) if is_device_time(frame) => self.set_clock(link),
            Step::SettingClock(link) if is_clock_ack(frame) => {
                check_ack(frame)?;
                self.announce_phone_type(link)
            }
            Step::AnnouncingPhoneType if is_phone_type_ack(frame) => {
                check_ack(frame)?;
                connected()
            }
            step => unchanged(step),
        }
    }

    /// The vendor app sets the clock on every connect, whatever the watch reported.
    fn set_clock(&self, link: Link) -> Advance {
        let wait = Request::Pause {
            milliseconds: WAIT_BEFORE_CLOCK_SET_MS,
        };
        let clock = link.send(set_device_time_command(
            self.config.now,
            self.config.offset,
        )?);
        Ok((Step::SettingClock(link), requesting(vec![wait, clock])))
    }

    /// The watch counts as connected on the phone-type ack where it takes the command, else on the clock ack.
    fn announce_phone_type(&self, link: Link) -> Advance {
        match self.config.phone_type_command {
            PhoneTypeCommand::Supported => {
                let announce = link.send(set_phone_type_command());
                Ok((Step::AnnouncingPhoneType, requesting(vec![announce])))
            }
            PhoneTypeCommand::Unsupported => connected(),
        }
    }
}

impl Session for KahaSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// The Nordic UART pair; every request fits one write of the smallest MTU.
#[derive(Debug, Clone, Copy)]
struct Link {
    write: Characteristic,
    notify: Characteristic,
}

impl Link {
    fn subscribe(&self) -> Request {
        Request::Subscribe(self.notify)
    }

    /// The facts leave the write type to the characteristic's properties, which the session cannot see.
    fn send(&self, frame: Vec<u8>) -> Request {
        Request::Write {
            characteristic: self.write,
            value: frame,
            with_response: true,
        }
    }
}

/// The vendor app asks for the MTU first and subscribes once it changes.
fn connect(characteristics: &[Characteristic]) -> Advance {
    let link = Link {
        write: require(characteristics, UART_WRITE)?,
        notify: require(characteristics, UART_NOTIFY)?,
    };
    let mtu_request = Request::RequestMtu { mtu: REQUESTED_MTU };
    Ok((Step::ExchangingMtu(link), requesting(vec![mtu_request])))
}

fn read_clock(link: Link) -> Advance {
    let requests = vec![
        link.subscribe(),
        Request::Pause {
            milliseconds: WAIT_BEFORE_CLOCK_READ_MS,
        },
        link.send(get_device_time_command()),
    ];
    Ok((Step::ReadingClock(link), requesting(requests)))
}

fn connected() -> Advance {
    Ok((Step::Finished, finished()))
}

fn require(characteristics: &[Characteristic], uuid: Uuid) -> Result<Characteristic, Error> {
    characteristics
        .iter()
        .copied()
        .find(|characteristic| characteristic.uuid == uuid)
        .ok_or(Error::MissingCharacteristic { uuid })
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

    const UART_SERVICE: Uuid = Uuid(0x6E40_0001_B5A3_F393_E0A9_E50E_24DC_CA9E);
    const WRITE: Characteristic = Characteristic {
        service: UART_SERVICE,
        uuid: UART_WRITE,
    };
    const NOTIFY: Characteristic = Characteristic {
        service: UART_SERVICE,
        uuid: UART_NOTIFY,
    };
    const BATTERY_LEVEL: Characteristic = Characteristic {
        service: Uuid::short(0x180F),
        uuid: Uuid::short(0x2A19),
    };
    const GET_DEVICE_TIME: [u8; 4] = [0x00, 0x06, 0x04, 0x00];
    const DEVICE_TIME_REPLY: [u8; 11] = [
        0x80, 0x06, 0x0B, 0x00, 0x14, 0x1A, 0x0B, 0x1D, 0x09, 0x3B, 0x2D,
    ];
    const SET_DEVICE_TIME: [u8; 14] = [
        0x00, 0x87, 0x0E, 0x00, 0x14, 0x1A, 0x0B, 0x1D, 0x0A, 0x00, 0x00, 0x2B, 0x05, 0x1E,
    ];
    const CLOCK_ACCEPTED: [u8; 5] = [0x80, 0x87, 0x05, 0x00, 0x01];
    const SET_PHONE_TYPE: [u8; 5] = [0x00, 0x86, 0x05, 0x00, 0x00];
    const LIVE_HEALTH: [u8; 9] = [0x06, 0x80, 0x09, 0x00, 0x48, 0xFF, 0xFF, 0x00, 0x00];
    const ANNOUNCING_WATCH: SessionConfig = SessionConfig {
        now: LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 10,
            minute: 0,
            second: 0,
        },
        offset: UtcOffset { minutes: 330 },
        phone_type_command: PhoneTypeCommand::Supported,
    };

    fn notified(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: NOTIFY,
            value: value.to_vec(),
        }
    }

    fn write(value: &[u8]) -> Request {
        Request::Write {
            characteristic: WRITE,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn session_reading_clock(config: SessionConfig) -> KahaSession {
        let mut session = KahaSession::new(config);
        let _ = session.handle(Event::Connected {
            characteristics: vec![WRITE, NOTIFY, BATTERY_LEVEL],
        });
        let _ = session.handle(Event::MtuChanged { mtu: 185 });
        session
    }

    fn session_setting_clock(config: SessionConfig) -> KahaSession {
        let mut session = session_reading_clock(config);
        let _ = session.handle(notified(&DEVICE_TIME_REPLY));
        session
    }

    fn requests_after(session: &mut KahaSession, event: Event) -> Option<Vec<Request>> {
        session.handle(event).ok().map(|progress| progress.requests)
    }

    fn kaha_error(result: Result<Progress, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_watch_without_the_uart_write_characteristic() {
        let mut session = KahaSession::new(ANNOUNCING_WATCH);
        let result = session.handle(Event::Connected {
            characteristics: vec![NOTIFY],
        });

        assert_eq!(
            kaha_error(result),
            Some(Error::MissingCharacteristic { uuid: UART_WRITE })
        );
    }

    #[test]
    fn asks_for_a_185_byte_mtu_once_services_are_found() {
        let mut session = KahaSession::new(ANNOUNCING_WATCH);
        let connected = Event::Connected {
            characteristics: vec![WRITE, NOTIFY],
        };

        assert_eq!(
            requests_after(&mut session, connected),
            Some(vec![Request::RequestMtu { mtu: 185 }])
        );
    }

    #[test]
    fn subscribes_then_reads_the_clock_a_second_after_the_mtu_changes() {
        let mut session = KahaSession::new(ANNOUNCING_WATCH);
        let _ = session.handle(Event::Connected {
            characteristics: vec![WRITE, NOTIFY],
        });

        assert_eq!(
            requests_after(&mut session, Event::MtuChanged { mtu: 185 }),
            Some(vec![
                Request::Subscribe(NOTIFY),
                Request::Pause {
                    milliseconds: 1_000
                },
                write(&GET_DEVICE_TIME),
            ])
        );
    }

    #[test]
    fn sets_the_clock_half_a_second_after_the_watch_reports_its_own() {
        let mut session = session_reading_clock(ANNOUNCING_WATCH);

        assert_eq!(
            requests_after(&mut session, notified(&DEVICE_TIME_REPLY)),
            Some(vec![
                Request::Pause { milliseconds: 500 },
                write(&SET_DEVICE_TIME)
            ])
        );
    }

    #[test]
    fn ignores_a_live_frame_while_waiting_for_the_watch_clock() {
        let mut session = session_reading_clock(ANNOUNCING_WATCH);

        assert_eq!(
            session.handle(notified(&LIVE_HEALTH)).ok(),
            Some(Progress::default())
        );
    }

    #[test]
    fn announces_the_phone_once_the_clock_is_accepted() {
        let mut session = session_setting_clock(ANNOUNCING_WATCH);

        assert_eq!(
            requests_after(&mut session, notified(&CLOCK_ACCEPTED)),
            Some(vec![write(&SET_PHONE_TYPE)])
        );
    }

    #[test]
    fn connects_on_the_clock_ack_when_the_watch_takes_no_phone_type() {
        let config = SessionConfig {
            phone_type_command: PhoneTypeCommand::Unsupported,
            ..ANNOUNCING_WATCH
        };
        let mut session = session_setting_clock(config);

        assert_eq!(
            session.handle(notified(&CLOCK_ACCEPTED)).ok(),
            Some(finished())
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_clock() {
        let mut session = session_setting_clock(ANNOUNCING_WATCH);
        let refused = session.handle(notified(&[0x80, 0x87, 0x05, 0x00, 0x00]));

        assert_eq!(
            kaha_error(refused),
            Some(Error::CommandRefused {
                command: 0x87,
                status: 0
            })
        );
    }
}
