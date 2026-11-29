use super::Error;
use super::commands::{
    HourFormat, TimeAck, band_info_request, decode_time_ack, set_local_time_command,
    set_phone_os_command, set_utc_time_command,
};
use super::frame::{Frame, decode_frame};
use super::link::Link;
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError, Uuid};
use crate::time::{LocalDateTime, UnixSeconds, UtcOffset};

const VENDOR_BASE_UUID: u128 = 0x0000_0000_BDA5_4672_84FF_AB1F_98E3_49B6;
const SHORT_UUID_SHIFT: u32 = 96;
const REPLIES: u16 = 0x1214;
const COMMANDS: u16 = 0x1215;
const HISTORY: u16 = 0x1216;
const NOTIFICATION_SPACING_MS: u32 = 500;
const MTU_AFTER_SUBSCRIBING_MS: u32 = 1_000;
const REQUESTED_MTU: u16 = 230;

/// The device type the watch's QR code names; it decides how the watch keeps its clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceType {
    /// Type 8; the vendor app connects only once the system has bonded it.
    C16,
    /// Type 9.
    N02,
    /// Type 10, which keeps local standard time: UTC plus the zone's offset without daylight saving.
    C16T { standard_offset: UtcOffset },
}

impl DeviceType {
    fn set_time_command(
        self,
        format: HourFormat,
        now: UnixSeconds,
        time_zone_id: &str,
    ) -> Result<Vec<u8>, Error> {
        match self {
            DeviceType::C16 | DeviceType::N02 => set_utc_time_command(format, now, time_zone_id),
            DeviceType::C16T { standard_offset } => {
                set_local_time_command(format, now, standard_offset, time_zone_id)
            }
        }
    }
}

/// What the phone knows before it connects; the device type comes from the QR code the watch was bound with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now.
    pub offset: UtcOffset,
    /// The phone's time-zone id, such as `Asia/Kolkata`, sent with the clock.
    pub time_zone_id: String,
    pub hour_format: HourFormat,
    pub device_type: DeviceType,
}

impl SessionConfig {
    fn set_time_command(&self) -> Result<Vec<u8>, Error> {
        let now = self.now.instant(self.offset).ok_or(Error::TimeOutOfRange)?;
        self.device_type
            .set_time_command(self.hour_format, now, &self.time_zone_id)
    }
}

/// One Wiiteer V1 sync: enable notifications, raise the MTU, send the handshake, then set the clock.
pub struct WiiteerSession {
    config: SessionConfig,
    step: Step,
}

enum Step {
    AwaitingServices,
    ExchangingMtu(Link),
    Handshaking(Link),
    SettingClock { link: Link, set_time: Vec<u8> },
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl WiiteerSession {
    pub fn new(config: SessionConfig) -> Self {
        WiiteerSession {
            config,
            step: Step::AwaitingServices,
        }
    }

    fn advance(&self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                connect(&characteristics)
            }
            (Step::ExchangingMtu(link), Event::MtuChanged { .. }) => handshake(link),
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if is(characteristic, REPLIES) => self.take_reply(step, &value),
            (step, _) => unchanged(step),
        }
    }

    /// Each notification carries one whole frame; one too short to name a command is nothing a step waits for.
    fn take_reply(&self, step: Step, value: &[u8]) -> Advance {
        let Ok(reply) = decode_frame(value) else {
            return unchanged(step);
        };
        match step {
            Step::Handshaking(link) if reply.answers(&set_phone_os_command()) => {
                self.set_clock(link)
            }
            Step::SettingClock { link, set_time } if reply.answers(&set_time) => {
                clock_answered(link, set_time, &reply)
            }
            step => unchanged(step),
        }
    }

    /// The vendor app also starts the sync from a 2 s timer, so any handshake result leads on.
    fn set_clock(&self, link: Link) -> Advance {
        let set_time = self.config.set_time_command()?;
        let mut requests = link.send_unanswered(band_info_request());
        requests.extend(link.send(set_time.clone()));
        Ok((Step::SettingClock { link, set_time }, requesting(requests)))
    }
}

impl Session for WiiteerSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// The vendor app enables 1214 at 500 ms and 1216 at 1000 ms after discovery, then asks for the MTU at 2000 ms.
fn connect(characteristics: &[Characteristic]) -> Advance {
    let replies = require(characteristics, REPLIES)?;
    let commands = require(characteristics, COMMANDS)?;
    let history = require(characteristics, HISTORY)?;
    let subscriptions = [replies, history].into_iter().flat_map(|characteristic| {
        [
            pause(NOTIFICATION_SPACING_MS),
            Request::Subscribe(characteristic),
        ]
    });
    let requests = subscriptions
        .chain([
            pause(MTU_AFTER_SUBSCRIBING_MS),
            Request::RequestMtu { mtu: REQUESTED_MTU },
        ])
        .collect();
    Ok((
        Step::ExchangingMtu(Link::new(commands)),
        requesting(requests),
    ))
}

fn handshake(link: Link) -> Advance {
    Ok((
        Step::Handshaking(link),
        requesting(link.send(set_phone_os_command())),
    ))
}

fn clock_answered(link: Link, set_time: Vec<u8>, reply: &Frame) -> Advance {
    match decode_time_ack(&reply.payload)? {
        TimeAck::SendAgain => {
            let requests = link.send(set_time.clone());
            Ok((Step::SettingClock { link, set_time }, requesting(requests)))
        }
        TimeAck::Accepted => Ok((Step::Finished, finished())),
    }
}

/// Wiiteer characteristics share one vendor base and differ in their 16-bit part.
const fn vendor_uuid(short_uuid: u16) -> Uuid {
    Uuid(VENDOR_BASE_UUID | ((short_uuid as u128) << SHORT_UUID_SHIFT))
}

fn is(characteristic: Characteristic, short_uuid: u16) -> bool {
    characteristic.uuid == vendor_uuid(short_uuid)
}

fn require(characteristics: &[Characteristic], short_uuid: u16) -> Result<Characteristic, Error> {
    characteristics
        .iter()
        .copied()
        .find(|characteristic| is(*characteristic, short_uuid))
        .ok_or(Error::MissingCharacteristic { uuid: short_uuid })
}

fn pause(milliseconds: u32) -> Request {
    Request::Pause { milliseconds }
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

    const SERVICE: Uuid = Uuid(0x0000_1214_BDA5_4672_84FF_AB1F_98E3_49B6);
    const C1214: Characteristic = Characteristic {
        service: SERVICE,
        uuid: Uuid(0x0000_1214_BDA5_4672_84FF_AB1F_98E3_49B6),
    };
    const C1215: Characteristic = Characteristic {
        service: SERVICE,
        uuid: Uuid(0x0000_1215_BDA5_4672_84FF_AB1F_98E3_49B6),
    };
    const C1216: Characteristic = Characteristic {
        service: SERVICE,
        uuid: Uuid(0x0000_1216_BDA5_4672_84FF_AB1F_98E3_49B6),
    };
    const PHONE_OS_ANDROID: [u8; 6] = [0x00, 0x02, 0x20, 0x00, 0xBD, 0x31];
    const PHONE_STATE_READY: [u8; 6] = [0x00, 0x02, 0x20, 0x01, 0xAD, 0x10];
    const BAND_INFO_REQUEST: [u8; 6] = [0x00, 0x02, 0x21, 0x00, 0x89, 0x62];
    const TIME_TAKEN: [u8; 6] = [0x00, 0x02, 0x10, 0x00, 0xD7, 0x91];
    const TIME_AGAIN: [u8; 6] = [0x00, 0x02, 0x10, 0x01, 0xC7, 0xB0];
    const BATTERY_FULL: [u8; 6] = [0x00, 0x02, 0x12, 0x64, 0x93, 0x15];
    const UTC_TIME_IN_KOLKATA: [u8; 22] = [
        0x00, 0x12, 0x10, 0x00, 0x48, 0xAA, 0x0B, 0x6B, 0x41, 0x73, 0x69, 0x61, 0x2F, 0x4B, 0x6F,
        0x6C, 0x6B, 0x61, 0x74, 0x61, 0x72, 0xE3,
    ];
    const LOCAL_TIME_IN_KOLKATA: [u8; 22] = [
        0x00, 0x12, 0x10, 0x00, 0xA0, 0xF7, 0x0B, 0x6B, 0x41, 0x73, 0x69, 0x61, 0x2F, 0x4B, 0x6F,
        0x6C, 0x6B, 0x61, 0x74, 0x61, 0xE3, 0xA4,
    ];
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };

    fn config(device_type: DeviceType) -> SessionConfig {
        SessionConfig {
            now: NOVEMBER_29_2026_10_AM,
            offset: INDIA,
            time_zone_id: "Asia/Kolkata".to_owned(),
            hour_format: HourFormat::TwentyFourHour,
            device_type,
        }
    }

    fn reply(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: C1214,
            value: value.to_vec(),
        }
    }

    fn write(value: &[u8]) -> Request {
        Request::Write {
            characteristic: C1215,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn connected() -> Event {
        Event::Connected {
            characteristics: vec![C1214, C1215, C1216],
        }
    }

    fn session_after_handshake(config: SessionConfig) -> WiiteerSession {
        let mut session = WiiteerSession::new(config);
        let _ = session.handle(connected());
        let _ = session.handle(Event::MtuChanged { mtu: 230 });
        session
    }

    fn session_setting_clock() -> WiiteerSession {
        let mut session = session_after_handshake(config(DeviceType::N02));
        let _ = session.handle(reply(&PHONE_STATE_READY));
        session
    }

    fn error_of(result: Result<Progress, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn rejects_a_watch_without_the_1215_command_characteristic() {
        let mut session = WiiteerSession::new(config(DeviceType::N02));
        let result = session.handle(Event::Connected {
            characteristics: vec![C1214, C1216],
        });

        assert_eq!(
            error_of(result),
            Some(Error::MissingCharacteristic { uuid: 0x1215 })
        );
    }

    #[test]
    fn enables_1214_then_1216_half_a_second_apart_then_asks_for_mtu_230() {
        let mut session = WiiteerSession::new(config(DeviceType::N02));

        assert_eq!(
            session
                .handle(connected())
                .ok()
                .map(|progress| progress.requests),
            Some(vec![
                Request::Pause { milliseconds: 500 },
                Request::Subscribe(C1214),
                Request::Pause { milliseconds: 500 },
                Request::Subscribe(C1216),
                Request::Pause {
                    milliseconds: 1_000
                },
                Request::RequestMtu { mtu: 230 },
            ])
        );
    }

    #[test]
    fn sends_the_android_handshake_once_the_mtu_is_raised() {
        let mut session = WiiteerSession::new(config(DeviceType::N02));
        let _ = session.handle(connected());

        assert_eq!(
            session
                .handle(Event::MtuChanged { mtu: 230 })
                .ok()
                .map(|progress| progress.requests),
            Some(vec![
                Request::Pause { milliseconds: 800 },
                write(&PHONE_OS_ANDROID)
            ])
        );
    }

    #[test]
    fn asks_band_info_then_sets_utc_time_after_the_handshake_reply() {
        let mut session = session_after_handshake(config(DeviceType::N02));

        assert_eq!(
            session
                .handle(reply(&PHONE_STATE_READY))
                .ok()
                .map(|progress| progress.requests),
            Some(vec![
                Request::Pause { milliseconds: 800 },
                write(&BAND_INFO_REQUEST),
                Request::Pause {
                    milliseconds: 2_000
                },
                Request::Pause { milliseconds: 800 },
                write(&UTC_TIME_IN_KOLKATA),
            ])
        );
    }

    #[test]
    fn sets_local_standard_time_on_a_c16_t() {
        let mut session = session_after_handshake(config(DeviceType::C16T {
            standard_offset: INDIA,
        }));
        let progress = session.handle(reply(&PHONE_STATE_READY));

        assert_eq!(
            progress.ok().map(|progress| progress.requests[4].clone()),
            Some(write(&LOCAL_TIME_IN_KOLKATA))
        );
    }

    #[test]
    fn rejects_a_phone_clock_past_2106() {
        let far_future = SessionConfig {
            now: LocalDateTime {
                year: 2107,
                ..NOVEMBER_29_2026_10_AM
            },
            ..config(DeviceType::N02)
        };
        let mut session = session_after_handshake(far_future);

        assert_eq!(
            error_of(session.handle(reply(&PHONE_STATE_READY))),
            Some(Error::TimeOutOfRange)
        );
    }

    #[test]
    fn ignores_a_reply_the_handshake_does_not_wait_for() {
        let mut session = session_after_handshake(config(DeviceType::N02));

        assert_eq!(
            session.handle(reply(&BATTERY_FULL)).ok(),
            Some(Progress::default())
        );
    }

    #[test]
    fn ignores_a_notification_too_short_for_a_frame() {
        let mut session = session_after_handshake(config(DeviceType::N02));

        assert_eq!(
            session.handle(reply(&[0x00, 0x02])).ok(),
            Some(Progress::default())
        );
    }

    #[test]
    fn sends_the_clock_again_when_the_watch_asks() {
        let mut session = session_setting_clock();

        assert_eq!(
            session
                .handle(reply(&TIME_AGAIN))
                .ok()
                .map(|progress| progress.requests),
            Some(vec![
                Request::Pause { milliseconds: 800 },
                write(&UTC_TIME_IN_KOLKATA)
            ])
        );
    }

    #[test]
    fn rejects_an_empty_time_ack() {
        let mut session = session_setting_clock();

        assert_eq!(
            error_of(session.handle(reply(&[0x00, 0x01, 0x10, 0x0C, 0x3E]))),
            Some(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    #[test]
    fn finishes_once_the_watch_takes_the_clock() {
        let mut session = session_setting_clock();

        assert_eq!(
            session
                .handle(reply(&TIME_TAKEN))
                .ok()
                .map(|progress| progress.finished),
            Some(true)
        );
    }
}
