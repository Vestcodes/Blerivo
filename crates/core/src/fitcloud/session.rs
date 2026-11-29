use super::link::{COMMANDS, Inbound, Link, REPLIES};
use super::packet::answer;
use super::{
    Error, Feature, MacAddress, Packet, SessionKey, UserId, bind_request, config_request,
    decode_bind_result, decode_device_info, decode_login_result, extra_firmware_request,
    is_extra_firmware_reply, login_request, sdk_functions_request, set_time_request,
};
use crate::session::{Characteristic, Event, Progress, Request, Session, SessionError};
use crate::time::LocalDateTime;

const SHORT_UUID_SHIFT: u32 = 96;
const REQUESTED_MTU: u16 = 515;

/// How the watch learns the user: NoiseFit binds on a new pairing and logs in on every later connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMode {
    Bind,
    Login,
}

impl AuthMode {
    fn request(self, user_id: &UserId) -> Vec<u8> {
        match self {
            AuthMode::Bind => bind_request(user_id),
            AuthMode::Login => login_request(user_id),
        }
    }

    fn decode_result(self, packet: &Packet) -> Result<(), Error> {
        match self {
            AuthMode::Bind => decode_bind_result(packet),
            AuthMode::Login => decode_login_result(packet),
        }
    }
}

/// What the phone knows before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time; the watch keeps no time zone.
    pub now: LocalDateTime,
    /// The app's account id, which the watch stores when bound.
    pub user_id: UserId,
    /// The watch's address, which with the user id keys the encryption the watch may switch on.
    pub address: MacAddress,
    pub auth: AuthMode,
}

/// One FitCloud connect: bind or log in, announce the SDK functions, read the features, then set the clock.
pub struct FitCloudSession {
    config: SessionConfig,
    link: Link,
    step: Step,
}

enum Step {
    AwaitingServices,
    ExchangingMtu,
    Authenticating,
    ReadingDeviceInfo,
    ReadingExtraFirmware,
    /// Waits until the watch has acknowledged every frame and the last write is done.
    Closing,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl FitCloudSession {
    pub fn new(config: SessionConfig) -> Self {
        let key = SessionKey::new(&config.user_id, config.address);
        FitCloudSession {
            config,
            link: Link::new(key),
            step: Step::AwaitingServices,
        }
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                connect(&characteristics)
            }
            (Step::ExchangingMtu, Event::MtuChanged { mtu }) => self.authenticate(mtu),
            (Step::Closing, Event::Written(_)) if self.link.is_idle() => {
                Ok((Step::Finished, finished()))
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if characteristic == REPLIES => self.receive(step, &value),
            (step, _) => unchanged(step),
        }
    }

    /// The facts subscribe to FF03 after the MTU exchange; the auth frame always goes plain.
    fn authenticate(&mut self, mtu: u16) -> Advance {
        self.link.after_mtu_exchange(mtu);
        let auth_request = self.config.auth.request(&self.config.user_id);
        let requests = std::iter::once(Request::Subscribe(REPLIES))
            .chain(self.link.send(vec![auth_request])?)
            .collect();
        Ok((Step::Authenticating, requesting(requests)))
    }

    /// Every packet of a watch frame goes to the step in turn.
    fn receive(&mut self, step: Step, notification: &[u8]) -> Advance {
        let Inbound {
            mut requests,
            packets,
        } = self.link.receive(notification)?;
        let mut step = step;
        for packet in &packets {
            let (next, progress) = self.take_packet(step, packet)?;
            step = next;
            requests.extend(progress.requests);
        }
        if self.is_closed(&step, &requests) {
            return Ok((Step::Finished, finished()));
        }
        Ok((step, requesting(requests)))
    }

    fn is_closed(&self, step: &Step, requests: &[Request]) -> bool {
        matches!(step, Step::Closing) && self.link.is_idle() && requests.is_empty()
    }

    fn take_packet(&mut self, step: Step, packet: &Packet) -> Advance {
        match step {
            Step::Authenticating => self.authenticated(packet),
            Step::ReadingDeviceInfo => self.identified(packet),
            Step::ReadingExtraFirmware if is_extra_firmware_reply(packet) => self.set_clock(),
            step => unchanged(step),
        }
    }

    fn authenticated(&mut self, packet: &Packet) -> Advance {
        let Some(()) = answer(self.config.auth.decode_result(packet))? else {
            return unchanged(Step::Authenticating);
        };
        let requests = self
            .link
            .send(vec![sdk_functions_request(), config_request()])?;
        Ok((Step::ReadingDeviceInfo, requesting(requests)))
    }

    /// The watch answers the extra firmware query only with feature 552, and the vendor app waits for it then.
    fn identified(&mut self, packet: &Packet) -> Advance {
        let Some(device) = answer(decode_device_info(packet))? else {
            return unchanged(Step::ReadingDeviceInfo);
        };
        let mut requests = self.link.send(vec![extra_firmware_request()])?;
        if device.supports(Feature::EXTRA_FIRMWARE) {
            return Ok((Step::ReadingExtraFirmware, requesting(requests)));
        }
        let (step, progress) = self.set_clock()?;
        requests.extend(progress.requests);
        Ok((step, requesting(requests)))
    }

    fn set_clock(&mut self) -> Advance {
        let requests = self.link.send(vec![set_time_request(self.config.now)?])?;
        Ok((Step::Closing, requesting(requests)))
    }
}

impl Session for FitCloudSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// FF02 and FF03 count only inside service 01FF.
fn connect(characteristics: &[Characteristic]) -> Advance {
    for characteristic in [COMMANDS, REPLIES] {
        require(characteristics, characteristic)?;
    }
    let mtu_request = Request::RequestMtu { mtu: REQUESTED_MTU };
    Ok((Step::ExchangingMtu, requesting(vec![mtu_request])))
}

fn require(characteristics: &[Characteristic], wanted: Characteristic) -> Result<(), Error> {
    if characteristics.contains(&wanted) {
        return Ok(());
    }
    let short_uuid = (wanted.uuid.0 >> SHORT_UUID_SHIFT) as u16;
    Err(Error::MissingCharacteristic { uuid: short_uuid })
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

    const LOGIN_RESULT: &str = "ab00000653040001030014000100";
    const REFUSED_LOGIN_RESULT: &str = "ab00000693c50001030014000101";
    const CONFIG_WITHOUT_FEATURES: &str = concat!(
        "ab00002e13c40002020021002911270000000000000000000000000000000000",
        "00000000000000000000000000000000000000000000",
    );
    const CONFIG_WITH_EXTRA_FIRMWARE: &str = concat!(
        "ab00003415ff0002020021002f112d0000000000000000000000000000000000",
        "00000000000000000000000000000000000000000006000000000001",
    );
    const EXTRA_FIRMWARE_REPLY: &str = "ab000008e24600030200e8000301010a";
    const SET_TIME: &str = "ab000009dde7000502000100046afa878f";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn config(auth: AuthMode) -> SessionConfig {
        SessionConfig {
            now: LocalDateTime {
                year: 2026,
                month: 11,
                day: 29,
                hour: 8,
                minute: 30,
                second: 15,
            },
            user_id: UserId::new("noise-user-1234"),
            address: MacAddress([0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]),
            auth,
        }
    }

    fn notified(frame: &str) -> Event {
        Event::Notified {
            characteristic: REPLIES,
            value: hex(frame),
        }
    }

    fn watch_ack(sequence: u8) -> Event {
        Event::Notified {
            characteristic: REPLIES,
            value: vec![0xAB, 0x10, 0, 0, 0, 0, 0, sequence],
        }
    }

    fn write(frame: &str) -> Request {
        Request::Write {
            characteristic: COMMANDS,
            value: hex(frame),
            with_response: true,
        }
    }

    fn connecting() -> Vec<Event> {
        vec![
            Event::Connected {
                characteristics: vec![COMMANDS, REPLIES],
            },
            Event::MtuChanged { mtu: 247 },
            Event::Subscribed(REPLIES),
            Event::Written(COMMANDS),
            watch_ack(1),
        ]
    }

    fn logged_in() -> Vec<Event> {
        let mut events = connecting();
        events.extend([
            notified(LOGIN_RESULT),
            Event::Written(COMMANDS),
            Event::Written(COMMANDS),
            watch_ack(2),
            Event::Written(COMMANDS),
            watch_ack(3),
        ]);
        events
    }

    fn plus(mut events: Vec<Event>, more: impl IntoIterator<Item = Event>) -> Vec<Event> {
        events.extend(more);
        events
    }

    /// Plays the events and returns what the last one brought.
    fn last_progress(auth: AuthMode, events: Vec<Event>) -> Result<Progress, Option<Error>> {
        let mut session = FitCloudSession::new(config(auth));
        let mut last = Progress::default();
        for event in events {
            last = session
                .handle(event)
                .map_err(|error| error.downcast_ref::<Error>().cloned())?;
        }
        Ok(last)
    }

    fn requests_after(events: Vec<Event>) -> Result<Vec<Request>, Option<Error>> {
        last_progress(AuthMode::Login, events).map(|progress| progress.requests)
    }

    #[test]
    fn rejects_a_watch_whose_ff02_is_outside_service_01ff() {
        let elsewhere = Characteristic {
            service: Uuid::short(0x1800),
            ..COMMANDS
        };
        let connected = Event::Connected {
            characteristics: vec![elsewhere, REPLIES],
        };

        assert_eq!(
            requests_after(vec![connected]),
            Err(Some(Error::MissingCharacteristic { uuid: 0xFF02 }))
        );
    }

    #[test]
    fn asks_for_a_515_byte_mtu_once_connected() {
        assert_eq!(
            requests_after(connecting()[..1].to_vec()),
            Ok(vec![Request::RequestMtu { mtu: 515 }])
        );
    }

    #[test]
    fn subscribes_to_ff03_then_logs_in_as_frame_1() {
        assert_eq!(
            requests_after(connecting()[..2].to_vec()),
            Ok(vec![
                Request::Subscribe(REPLIES),
                write(concat!(
                    "ab000025b413000103001300206e6f6973652d757365722d3132333400000000",
                    "00000000000000000000000000",
                )),
            ])
        );
    }

    #[test]
    fn binds_instead_on_a_new_pairing() {
        let progress = last_progress(AuthMode::Bind, connecting()[..2].to_vec());

        assert_eq!(
            progress.map(|progress| progress.requests[1].clone()),
            Ok(write(concat!(
                "ab0000257448000103001100206e6f6973652d757365722d3132333400000000",
                "00000000000000000000000000",
            )))
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_login() {
        assert_eq!(
            requests_after(plus(connecting(), [notified(REFUSED_LOGIN_RESULT)])),
            Err(Some(Error::Rejected { status: 1 }))
        );
    }

    #[test]
    fn ignores_a_battery_push_while_logging_in() {
        let battery_push = notified("ab00000ac82100090200ca000501ff000150");

        assert_eq!(
            requests_after(plus(connecting(), [battery_push])),
            Ok(vec![write("ab10000000000009")])
        );
    }

    #[test]
    fn acknowledges_the_login_then_announces_the_sdk_functions() {
        assert_eq!(
            requests_after(plus(connecting(), [notified(LOGIN_RESULT)])),
            Ok(vec![
                write("ab10000000000001"),
                write("ab00000967f90002020050000400000007"),
            ])
        );
    }

    #[test]
    fn reads_the_config_once_the_sdk_functions_are_acknowledged() {
        let events = plus(connecting(), [notified(LOGIN_RESULT), watch_ack(2)]);

        assert_eq!(
            requests_after(events),
            Ok(vec![write("ab0000050a7800030200200000")])
        );
    }

    #[test]
    fn asks_for_extra_firmware_after_the_config() {
        assert_eq!(
            requests_after(plus(logged_in(), [notified(CONFIG_WITHOUT_FEATURES)])),
            Ok(vec![
                write("ab10000000000002"),
                write("ab000005f7c900040200e70000"),
            ])
        );
    }

    #[test]
    fn sets_the_clock_once_extra_firmware_is_acknowledged_without_feature_552() {
        let events = plus(
            logged_in(),
            [notified(CONFIG_WITHOUT_FEATURES), watch_ack(4)],
        );

        assert_eq!(requests_after(events), Ok(vec![write(SET_TIME)]));
    }

    #[test]
    fn waits_for_the_extra_firmware_reply_with_feature_552() {
        let events = plus(
            logged_in(),
            [notified(CONFIG_WITH_EXTRA_FIRMWARE), watch_ack(4)],
        );

        assert_eq!(requests_after(events), Ok(Vec::new()));
    }

    #[test]
    fn sets_the_clock_after_the_extra_firmware_reply() {
        let events = plus(
            logged_in(),
            [
                notified(CONFIG_WITH_EXTRA_FIRMWARE),
                watch_ack(4),
                notified(EXTRA_FIRMWARE_REPLY),
            ],
        );

        assert_eq!(
            requests_after(events),
            Ok(vec![write("ab10000000000003"), write(SET_TIME)])
        );
    }

    #[test]
    fn finishes_once_the_watch_acknowledges_the_clock() {
        let events = plus(
            logged_in(),
            [
                notified(CONFIG_WITHOUT_FEATURES),
                watch_ack(4),
                Event::Written(COMMANDS),
                watch_ack(5),
            ],
        );

        assert_eq!(
            last_progress(AuthMode::Login, events).map(|progress| progress.finished),
            Ok(true)
        );
    }

    #[test]
    fn ignores_notifications_from_another_characteristic() {
        let elsewhere = Event::Notified {
            characteristic: COMMANDS,
            value: hex(LOGIN_RESULT),
        };

        assert_eq!(
            requests_after(plus(connecting(), [elsewhere])),
            Ok(Vec::new())
        );
    }
}
