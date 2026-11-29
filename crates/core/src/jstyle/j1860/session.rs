use super::commands::{SET_TIME, get_device_time_command, set_time_command};
use crate::jstyle::{Error, is_reply_to};
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError, Uuid};
use crate::time::{LocalDateTime, UtcOffset};

const COMMANDS: u16 = 0xFFF6;
const REPLIES: u16 = 0xFFF7;
const REQUESTED_MTU: u16 = 512;
const CLOCK_AFTER_CONNECTING_MS: u32 = 2_000;

/// What the phone knows before it connects; the watch keeps no bind or keys between syncs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now, daylight saving included, which the watch takes with the clock.
    pub offset: UtcOffset,
}

/// One J-Style 1860 sync: turn on FFF7, raise the MTU, read the watch clock, then set it.
pub struct J1860Session {
    config: SessionConfig,
    step: Step,
}

enum Step {
    AwaitingServices,
    SettingClock,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl J1860Session {
    pub fn new(config: SessionConfig) -> Self {
        J1860Session {
            config,
            step: Step::AwaitingServices,
        }
    }

    fn advance(&self, step: Step, event: Event) -> Advance {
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
            ) if is(characteristic, REPLIES) => take_reply(step, &value),
            (step, _) => unchanged(step),
        }
    }

    /// The vendor app reads the clock once FFF7 is on and sets it from a timer 2 s after that.
    fn connect(&self, characteristics: &[Characteristic]) -> Advance {
        let replies = require(characteristics, REPLIES)?;
        let link = Link {
            commands: require(characteristics, COMMANDS)?,
        };
        let requests = vec![
            Request::Subscribe(replies),
            Request::RequestMtu { mtu: REQUESTED_MTU },
            link.send(get_device_time_command()),
            Request::Pause {
                milliseconds: CLOCK_AFTER_CONNECTING_MS,
            },
            link.send(set_time_command(self.config.now, self.config.offset)?),
        ];
        Ok((Step::SettingClock, requesting(requests)))
    }
}

impl Session for J1860Session {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// The device-time reply and anything else no step waits for leave the step as it is.
fn take_reply(step: Step, reply: &[u8]) -> Advance {
    match step {
        Step::SettingClock if is_reply_to(reply, SET_TIME) => Ok((Step::Finished, finished())),
        step => unchanged(step),
    }
}

/// FFF6 takes each 16-byte frame whole, with response; the vendor app writes the next once a write completes.
#[derive(Debug, Clone, Copy)]
struct Link {
    commands: Characteristic,
}

impl Link {
    fn send(&self, frame: Vec<u8>) -> Request {
        Request::Write {
            characteristic: self.commands,
            value: frame,
            with_response: true,
        }
    }
}

fn is(characteristic: Characteristic, short_uuid: u16) -> bool {
    characteristic.uuid == Uuid::short(short_uuid)
}

fn require(characteristics: &[Characteristic], short_uuid: u16) -> Result<Characteristic, Error> {
    characteristics
        .iter()
        .copied()
        .find(|characteristic| is(*characteristic, short_uuid))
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

    const SERVICE: Uuid = Uuid::short(0xFFF0);
    const FFF6: Characteristic = Characteristic {
        service: SERVICE,
        uuid: Uuid::short(0xFFF6),
    };
    const FFF7: Characteristic = Characteristic {
        service: SERVICE,
        uuid: Uuid::short(0xFFF7),
    };
    const GET_DEVICE_TIME: [u8; 16] = [
        0x41, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x41,
    ];
    const SET_TIME_IN_INDIA: [u8; 16] = [
        0x01, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0x4A, 0x81, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x7A,
    ];
    const DEVICE_TIME_REPLY: [u8; 12] = [
        0x41, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0xC8, 0x26, 0x12, 0x31,
    ];
    const SET_TIME_REPLY: [u8; 2] = [0x01, 0xF4];
    const INDIA_EVENING: SessionConfig = SessionConfig {
        now: LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 19,
            minute: 30,
            second: 5,
        },
        offset: UtcOffset { minutes: 330 },
    };

    fn connected() -> Event {
        Event::Connected {
            characteristics: vec![FFF6, FFF7],
        }
    }

    fn reply(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: FFF7,
            value: value.to_vec(),
        }
    }

    fn write(value: &[u8]) -> Request {
        Request::Write {
            characteristic: FFF6,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn session_setting_clock() -> J1860Session {
        let mut session = J1860Session::new(INDIA_EVENING);
        let _ = session.handle(connected());
        session
    }

    fn error_of(result: Result<Progress, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_watch_without_the_fff6_command_characteristic() {
        let mut session = J1860Session::new(INDIA_EVENING);
        let result = session.handle(Event::Connected {
            characteristics: vec![FFF7],
        });

        assert_eq!(
            error_of(result),
            Some(Error::MissingCharacteristic { uuid: 0xFFF6 })
        );
    }

    #[test]
    fn turns_on_fff7_raises_the_mtu_reads_the_clock_then_sets_it_2_s_later() {
        let mut session = J1860Session::new(INDIA_EVENING);

        assert_eq!(
            session
                .handle(connected())
                .ok()
                .map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(FFF7),
                Request::RequestMtu { mtu: 512 },
                write(&GET_DEVICE_TIME),
                Request::Pause {
                    milliseconds: 2_000
                },
                write(&SET_TIME_IN_INDIA),
            ])
        );
    }

    #[test]
    fn rejects_a_phone_clock_after_2099() {
        let config = SessionConfig {
            now: LocalDateTime {
                year: 2100,
                ..INDIA_EVENING.now
            },
            ..INDIA_EVENING
        };
        let mut session = J1860Session::new(config);

        assert_eq!(
            error_of(session.handle(connected())),
            Some(Error::YearOutOfRange { year: 2100 })
        );
    }

    #[test]
    fn ignores_the_device_time_reply_while_setting_the_clock() {
        let mut session = session_setting_clock();

        assert_eq!(
            session.handle(reply(&DEVICE_TIME_REPLY)).ok(),
            Some(Progress::default())
        );
    }

    #[test]
    fn ignores_a_set_time_reply_on_another_characteristic() {
        let mut session = session_setting_clock();
        let elsewhere = Event::Notified {
            characteristic: FFF6,
            value: SET_TIME_REPLY.to_vec(),
        };

        assert_eq!(session.handle(elsewhere).ok(), Some(Progress::default()));
    }

    #[test]
    fn finishes_once_the_watch_takes_the_clock() {
        let mut session = session_setting_clock();

        assert_eq!(
            session
                .handle(reply(&SET_TIME_REPLY))
                .ok()
                .map(|progress| progress.finished),
            Some(true)
        );
    }
}
