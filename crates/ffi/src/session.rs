use std::fmt;
use std::sync::Mutex;

use blerivo_core::moyoung::{BindId, HistoryDays, MoyoungSession, SessionConfig};
use blerivo_core::session as core;
use blerivo_core::time::{LocalDateTime as CoreLocalDateTime, UtcOffset};

use crate::readings::Sample;

const SIG_BASE_TAIL: &str = "00001000800000805f9b34fb";
const SHORT_UUID_DIGITS: usize = 4;
const UUID_32_DIGITS: usize = 8;
const FULL_UUID_DIGITS: usize = 32;
const UUID_GROUP_ENDS: [usize; 4] = [8, 12, 16, 20];

/// A GATT characteristic; UUIDs come back in the 36-character form and are accepted in 4, 8 or 36 characters.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Characteristic {
    pub service: String,
    pub uuid: String,
}

/// Run requests one at a time, in order, and report each completion with an [`Event`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Request {
    Subscribe {
        characteristic: Characteristic,
    },
    Read {
        characteristic: Characteristic,
    },
    Write {
        characteristic: Characteristic,
        value: Vec<u8>,
        with_response: bool,
    },
    /// On iOS, which picks the MTU itself, answer with `maximumWriteValueLength(for: .withoutResponse) + 3`.
    RequestMtu {
        mtu: u16,
    },
    /// Wait before the next request; no event follows.
    Pause {
        milliseconds: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Event {
    /// Services are discovered; list every characteristic the watch has.
    Connected {
        characteristics: Vec<Characteristic>,
    },
    Subscribed {
        characteristic: Characteristic,
    },
    Read {
        characteristic: Characteristic,
        value: Vec<u8>,
    },
    Notified {
        characteristic: Characteristic,
        value: Vec<u8>,
    },
    Written {
        characteristic: Characteristic,
    },
    MtuChanged {
        mtu: u16,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Progress {
    pub requests: Vec<Request>,
    pub samples: Vec<Sample>,
    pub finished: bool,
}

/// The phone's wall-clock time, without a time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct LocalDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct MoyoungConfig {
    pub now: LocalDateTime,
    pub utc_offset_minutes: i16,
    /// When the watch was first bound, in milliseconds since 1970; on a first bind, now, kept once the sync finishes.
    pub bind_time_milliseconds: Option<u64>,
    /// The function bits of the watch's FEEA advertisement.
    pub function_bits: Option<u16>,
    pub history_days: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum SessionError {
    InvalidUuid {
        value: String,
    },
    Watch {
        message: String,
    },
    /// An earlier call panicked; start a new session.
    Interrupted,
}

impl fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::InvalidUuid { value } => write!(formatter, "{value} is not a UUID"),
            SessionError::Watch { message } => write!(formatter, "{message}"),
            SessionError::Interrupted => write!(formatter, "an earlier call panicked"),
        }
    }
}

impl std::error::Error for SessionError {}

/// One conversation with one watch; feed it every Bluetooth event and run the requests it returns.
#[derive(uniffi::Object)]
pub struct WatchSession {
    driver: Mutex<Box<dyn core::Session + Send>>,
}

#[uniffi::export]
impl WatchSession {
    #[uniffi::constructor]
    pub fn moyoung(config: MoyoungConfig) -> Self {
        WatchSession {
            driver: Mutex::new(Box::new(MoyoungSession::new(config.into()))),
        }
    }

    pub fn handle(&self, event: Event) -> Result<Progress, SessionError> {
        let event = core::Event::try_from(event)?;
        let mut driver = self.driver.lock().map_err(|_| SessionError::Interrupted)?;
        driver
            .handle(event)
            .map(Progress::from)
            .map_err(|error| SessionError::Watch {
                message: error.to_string(),
            })
    }
}

impl From<MoyoungConfig> for SessionConfig {
    fn from(config: MoyoungConfig) -> Self {
        SessionConfig {
            now: config.now.into(),
            offset: UtcOffset {
                minutes: config.utc_offset_minutes,
            },
            bind_id: config.bind_time_milliseconds.map(BindId::from_bind_time),
            function_bits: config.function_bits,
            history_days: HistoryDays::new(config.history_days),
        }
    }
}

impl From<LocalDateTime> for CoreLocalDateTime {
    fn from(time: LocalDateTime) -> Self {
        CoreLocalDateTime {
            year: time.year,
            month: time.month,
            day: time.day,
            hour: time.hour,
            minute: time.minute,
            second: time.second,
        }
    }
}

impl From<core::Progress> for Progress {
    fn from(progress: core::Progress) -> Self {
        Progress {
            requests: progress.requests.into_iter().map(Request::from).collect(),
            samples: progress.samples.into_iter().map(Sample::from).collect(),
            finished: progress.finished,
        }
    }
}

impl From<core::Request> for Request {
    fn from(request: core::Request) -> Self {
        match request {
            core::Request::Subscribe(characteristic) => Request::Subscribe {
                characteristic: characteristic.into(),
            },
            core::Request::Read(characteristic) => Request::Read {
                characteristic: characteristic.into(),
            },
            core::Request::Write {
                characteristic,
                value,
                with_response,
            } => Request::Write {
                characteristic: characteristic.into(),
                value,
                with_response,
            },
            core::Request::RequestMtu { mtu } => Request::RequestMtu { mtu },
            core::Request::Pause { milliseconds } => Request::Pause { milliseconds },
        }
    }
}

impl TryFrom<Event> for core::Event {
    type Error = SessionError;

    fn try_from(event: Event) -> Result<Self, SessionError> {
        Ok(match event {
            Event::Connected { characteristics } => core::Event::Connected {
                characteristics: characteristics
                    .iter()
                    .map(core::Characteristic::try_from)
                    .collect::<Result<_, _>>()?,
            },
            Event::Subscribed { characteristic } => {
                core::Event::Subscribed((&characteristic).try_into()?)
            }
            Event::Read {
                characteristic,
                value,
            } => core::Event::Read {
                characteristic: (&characteristic).try_into()?,
                value,
            },
            Event::Notified {
                characteristic,
                value,
            } => core::Event::Notified {
                characteristic: (&characteristic).try_into()?,
                value,
            },
            Event::Written { characteristic } => {
                core::Event::Written((&characteristic).try_into()?)
            }
            Event::MtuChanged { mtu } => core::Event::MtuChanged { mtu },
        })
    }
}

impl From<core::Characteristic> for Characteristic {
    fn from(characteristic: core::Characteristic) -> Self {
        Characteristic {
            service: uuid_text(characteristic.service),
            uuid: uuid_text(characteristic.uuid),
        }
    }
}

impl TryFrom<&Characteristic> for core::Characteristic {
    type Error = SessionError;

    fn try_from(characteristic: &Characteristic) -> Result<Self, SessionError> {
        Ok(core::Characteristic {
            service: parse_uuid(&characteristic.service)?,
            uuid: parse_uuid(&characteristic.uuid)?,
        })
    }
}

fn uuid_text(uuid: core::Uuid) -> String {
    let digits = format!("{:032x}", uuid.0);
    let mut text = String::with_capacity(digits.len() + UUID_GROUP_ENDS.len());
    let mut start = 0;
    for end in UUID_GROUP_ENDS {
        text.push_str(&digits[start..end]);
        text.push('-');
        start = end;
    }
    text.push_str(&digits[start..]);
    text
}

/// Accepts the 16- and 32-bit forms on the Bluetooth SIG base, which iOS reports, and the full form.
fn parse_uuid(text: &str) -> Result<core::Uuid, SessionError> {
    let invalid = || SessionError::InvalidUuid {
        value: text.to_owned(),
    };
    let digits: String = text.chars().filter(|&character| character != '-').collect();
    if !digits
        .chars()
        .all(|character| character.is_ascii_hexdigit())
    {
        return Err(invalid());
    }
    let full = match digits.len() {
        SHORT_UUID_DIGITS => format!("0000{digits}{SIG_BASE_TAIL}"),
        UUID_32_DIGITS => format!("{digits}{SIG_BASE_TAIL}"),
        FULL_UUID_DIGITS => digits,
        _ => return Err(invalid()),
    };
    u128::from_str_radix(&full, 16)
        .map(core::Uuid)
        .map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn characteristic(service: &str, uuid: &str) -> Characteristic {
        Characteristic {
            service: service.to_owned(),
            uuid: uuid.to_owned(),
        }
    }

    fn moyoung_session() -> WatchSession {
        WatchSession::moyoung(MoyoungConfig {
            now: LocalDateTime {
                year: 2026,
                month: 11,
                day: 29,
                hour: 8,
                minute: 0,
                second: 0,
            },
            utc_offset_minutes: 330,
            bind_time_milliseconds: None,
            function_bits: None,
            history_days: 1,
        })
    }

    #[test]
    fn reads_the_short_uuid_ios_reports_on_the_sig_base() {
        assert_eq!(
            parse_uuid("FEE2"),
            Ok(blerivo_core::session::Uuid::short(0xFEE2))
        );
    }

    #[test]
    fn reads_a_32_bit_uuid_on_the_sig_base() {
        assert_eq!(
            parse_uuid("0000FEE2"),
            Ok(blerivo_core::session::Uuid::short(0xFEE2))
        );
    }

    #[test]
    fn rejects_a_uuid_with_a_sign() {
        assert_eq!(
            parse_uuid("+fee"),
            Err(SessionError::InvalidUuid {
                value: "+fee".to_owned()
            })
        );
    }

    #[test]
    fn writes_a_uuid_in_its_36_character_form() {
        assert_eq!(
            uuid_text(blerivo_core::session::Uuid::short(0xFEE2)),
            "0000fee2-0000-1000-8000-00805f9b34fb"
        );
    }

    #[test]
    fn starts_a_moyoung_sync_by_subscribing_to_its_replies() {
        let connected = Event::Connected {
            characteristics: ["FEE1", "FEE2", "FEE3"]
                .map(|uuid| characteristic("FEEA", uuid))
                .to_vec(),
        };

        assert_eq!(
            moyoung_session()
                .handle(connected)
                .map(|progress| progress.requests.first().cloned()),
            Ok(Some(Request::Subscribe {
                characteristic: characteristic(
                    "0000feea-0000-1000-8000-00805f9b34fb",
                    "0000fee3-0000-1000-8000-00805f9b34fb"
                )
            }))
        );
    }

    #[test]
    fn names_an_event_uuid_it_cannot_read() {
        let written = Event::Written {
            characteristic: characteristic("FEEA", "not-a-uuid"),
        };

        assert_eq!(
            moyoung_session().handle(written),
            Err(SessionError::InvalidUuid {
                value: "not-a-uuid".to_owned()
            })
        );
    }

    #[test]
    fn reports_a_watch_without_its_command_characteristic() {
        let connected = Event::Connected {
            characteristics: vec![characteristic("FEEA", "FEE1")],
        };

        assert!(matches!(
            moyoung_session().handle(connected),
            Err(SessionError::Watch { .. })
        ));
    }
}
