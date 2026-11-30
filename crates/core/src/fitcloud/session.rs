use std::num::NonZeroU8;

use super::link::{
    COMMANDS, HISTORY_STREAM_END_HEADER, Inbound, LIVE_ECG_END_HEADER, Link, REPLIES,
};
use super::live_ecg::LiveEcg;
use super::packet::answer;
use super::sync::HistorySync;
use super::{
    DeviceInfo, Error, Feature, HealthTypes, LiveLayout, MacAddress, Packet, SessionKey, UserId,
    bind_request, config_request, decode_bind_result, decode_device_info, decode_live_reading,
    decode_login_result, extra_firmware_request, is_extra_firmware_reply, live_ecg_request,
    live_measurement_request, login_request, sdk_functions_request, set_time_request,
    stop_live_ecg_request, stop_live_measurement_request,
};
use crate::readings::Sample;
use crate::session::{
    Characteristic, Clock, Event, LiveMeasurement, LiveSettings, Progress, Request, Session,
    SessionError, UnsupportedMeasurement,
};
use crate::time::{LocalDateTime, UtcOffset};

const SHORT_UUID_SHIFT: u32 = 96;
const REQUESTED_MTU: u16 = 515;
/// The longest a live measurement runs; the app stops it sooner.
const LONGEST_LIVE_MINUTES: NonZeroU8 = NonZeroU8::MAX;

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
    /// The offset in force now; the watch records local time, so history is read at this offset.
    pub offset: UtcOffset,
    /// The app's account id, which the watch stores when bound.
    pub user_id: UserId,
    /// The watch's address, which with the user id keys the encryption the watch may switch on.
    pub address: MacAddress,
    pub auth: AuthMode,
}

/// One FitCloud session: bind or log in, announce the SDK functions, read the features, set the clock, then pull
/// the history or stream a live measurement.
pub struct FitCloudSession {
    config: SessionConfig,
    purpose: Purpose,
    link: Link,
    step: Step,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveStream),
    LiveEcg(Clock),
}

/// A live measurement: what was asked for, its health types, and the clock that dates each reading.
#[derive(Clone, Copy)]
struct LiveStream {
    measurement: LiveMeasurement,
    types: HealthTypes,
    clock: Clock,
}

enum Step {
    AwaitingServices,
    ExchangingMtu,
    Authenticating,
    ReadingDeviceInfo,
    ReadingExtraFirmware(DeviceInfo),
    Syncing(HistorySync),
    Streaming(LiveStream, LiveLayout),
    StreamingEcg(LiveEcg),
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
            purpose: Purpose::History,
            link: Link::new(key),
            step: Step::AwaitingServices,
        }
    }

    /// Streams heart rate, SpO2, blood pressure, stress, skin temperature or the ECG until stopped.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let purpose = match live.measurement {
            LiveMeasurement::Ecg => Purpose::LiveEcg(live.clock),
            measurement => Purpose::Live(LiveStream {
                measurement,
                types: HealthTypes::try_from(measurement)?,
                clock: live.clock,
            }),
        };
        Ok(FitCloudSession {
            purpose,
            ..Self::new(config)
        })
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
                Step::Syncing(mut history),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if characteristic == REPLIES
                && history.is_receiving_raw_stream()
                && self.link.is_raw_data(&value, HISTORY_STREAM_END_HEADER) =>
            {
                history.take_raw_stream(&value)?;
                unchanged(Step::Syncing(history))
            }
            (
                Step::StreamingEcg(mut ecg),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if characteristic == REPLIES
                && ecg.is_receiving_raw_stream()
                && self.link.is_raw_data(&value, LIVE_ECG_END_HEADER) =>
            {
                let progress = Progress {
                    ecg_recordings: ecg.take_raw_stream(&value).into_iter().collect(),
                    ..Progress::default()
                };
                Ok((Step::StreamingEcg(ecg), progress))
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

    /// The link's acknowledgements go out before whatever the frame's packets call for.
    fn receive(&mut self, step: Step, notification: &[u8]) -> Advance {
        let Inbound {
            requests: acknowledgements,
            packets,
        } = self.link.receive(notification)?;
        let (step, progress) = self.take_packets(step, &packets)?;
        let requests: Vec<Request> = acknowledgements
            .into_iter()
            .chain(progress.requests)
            .collect();
        if self.is_closed(&step, &requests) {
            let progress = Progress {
                requests,
                finished: true,
                ..progress
            };
            return Ok((Step::Finished, progress));
        }
        Ok((
            step,
            Progress {
                requests,
                ..progress
            },
        ))
    }

    /// A watch frame may carry several packets; each goes to the step in turn.
    fn take_packets(&mut self, step: Step, packets: &[Packet]) -> Advance {
        let start = (step, Progress::default());
        packets
            .iter()
            .try_fold(start, |(step, mut gathered), packet| {
                let (next, progress) = self.take_packet(step, packet)?;
                gathered.requests.extend(progress.requests);
                gathered.samples.extend(progress.samples);
                gathered.ecg_recordings.extend(progress.ecg_recordings);
                Ok((next, gathered))
            })
    }

    fn is_closed(&self, step: &Step, requests: &[Request]) -> bool {
        matches!(step, Step::Closing) && self.link.is_idle() && requests.is_empty()
    }

    fn take_packet(&mut self, step: Step, packet: &Packet) -> Advance {
        match step {
            Step::Authenticating => self.authenticated(packet),
            Step::ReadingDeviceInfo => self.identified(packet),
            Step::ReadingExtraFirmware(device) if is_extra_firmware_reply(packet) => {
                self.set_clock_then_start(device)
            }
            Step::Syncing(history) => self.take_history(history, packet),
            Step::Streaming(stream, layout) => take_live_reading(stream, layout, packet),
            Step::StreamingEcg(ecg) => self.take_live_ecg(ecg, packet),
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
            return Ok((Step::ReadingExtraFirmware(device), requesting(requests)));
        }
        let (step, progress) = self.set_clock_then_start(device)?;
        requests.extend(progress.requests);
        Ok((step, requesting(requests)))
    }

    /// The vendor app sets the clock before every sync.
    fn set_clock_then_start(&mut self, device: DeviceInfo) -> Advance {
        let mut packets = vec![set_time_request(self.config.now)?];
        let step = match self.purpose {
            Purpose::History => {
                let history = HistorySync::new(device, self.config.offset);
                packets.extend(history.queries());
                Step::Syncing(history)
            }
            Purpose::Live(stream) => {
                let layout = LiveLayout::of(&device);
                if !layout.can_stream(stream.measurement) {
                    return Err(UnsupportedMeasurement(stream.measurement).into());
                }
                packets.push(live_measurement_request(stream.types, LONGEST_LIVE_MINUTES));
                Step::Streaming(stream, layout)
            }
            Purpose::LiveEcg(clock) => {
                packets.push(live_ecg_request());
                Step::StreamingEcg(LiveEcg::new(clock))
            }
        };
        let requests = self.link.send(packets)?;
        Ok((step, requesting(requests)))
    }

    /// The link acknowledges the watch's end frame; the ECG stop follows it.
    fn take_live_ecg(&mut self, mut ecg: LiveEcg, packet: &Packet) -> Advance {
        if !ecg.take_packet(packet)? {
            return unchanged(Step::StreamingEcg(ecg));
        }
        let requests = self.link.send(vec![stop_live_ecg_request()])?;
        Ok((Step::Closing, requesting(requests)))
    }

    fn take_history(&mut self, mut history: HistorySync, packet: &Packet) -> Advance {
        let Some(answered) = history.take(packet)? else {
            return unchanged(Step::Syncing(history));
        };
        let progress = Progress {
            requests: self.link.send(answered.packets)?,
            samples: answered.samples,
            ecg_recordings: answered.ecg_recordings,
            ..Progress::default()
        };
        if history.is_done() {
            return Ok((Step::Closing, progress));
        }
        Ok((Step::Syncing(history), progress))
    }
}

impl Session for FitCloudSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    /// A live measurement closes once the watch has acknowledged the stop; anything else ends at once.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let stop = match std::mem::replace(&mut self.step, Step::Finished) {
            Step::Streaming(..) => stop_live_measurement_request(),
            Step::StreamingEcg(_) => stop_live_ecg_request(),
            _ => return Ok(finished()),
        };
        let requests = self.link.send(vec![stop])?;
        self.step = Step::Closing;
        Ok(requesting(requests))
    }
}

/// Other packets, such as battery pushes, go by unread.
fn take_live_reading(stream: LiveStream, layout: LiveLayout, packet: &Packet) -> Advance {
    let measurement = match answer(decode_live_reading(packet, layout))? {
        Some(reading) => reading.value_of(stream.measurement)?,
        None => None,
    };
    let now = (stream.clock)();
    let samples = measurement
        .map(|measurement| Sample {
            start: now,
            end: now,
            measurement,
        })
        .into_iter()
        .collect();
    let progress = Progress {
        samples,
        ..Progress::default()
    };
    Ok((Step::Streaming(stream, layout), progress))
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
    use crate::readings::{EcgRecording, Measurement, Sample, SleepStage};
    use crate::session::Uuid;
    use crate::time::UnixSeconds;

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
    const CONFIG_WITH_HISTORY: &str = concat!(
        "ab000032546a0002020021002d112b0000000000000040240f00000000000000",
        "0000000000000000000000000000000000000000080400000010",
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
            offset: UtcOffset { minutes: 330 },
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

    const LIVE_RESULT: &str = "ab000010c7de000a050024000b0000000000004862507810";

    fn session_clock() -> UnixSeconds {
        UnixSeconds(1_796_000_000)
    }

    /// Plays the events on a live heart-rate session and hands back the session.
    fn live_heart_rate_after(events: Vec<Event>) -> Result<FitCloudSession, SessionError> {
        live_after(LiveMeasurement::HeartRate, events)
    }

    fn live_after(
        measurement: LiveMeasurement,
        events: Vec<Event>,
    ) -> Result<FitCloudSession, SessionError> {
        let live = LiveSettings {
            measurement,
            clock: session_clock,
        };
        let mut session = FitCloudSession::live(config(AuthMode::Login), live)?;
        for event in events {
            session.handle(event)?;
        }
        Ok(session)
    }

    fn clock_set() -> Vec<Event> {
        plus(
            logged_in(),
            [notified(CONFIG_WITHOUT_FEATURES), watch_ack(4)],
        )
    }

    fn streaming() -> Vec<Event> {
        plus(clock_set(), [watch_ack(5)])
    }

    fn live_progress(events: Vec<Event>, last: Event) -> Result<Progress, SessionError> {
        live_heart_rate_after(events)?.handle(last)
    }

    #[test]
    fn starts_the_live_measurement_once_the_clock_is_set() {
        let progress = live_progress(clock_set(), watch_ack(5));

        assert_eq!(
            progress.map(|progress| progress.requests).ok(),
            Some(vec![write("ab00000982ce00060500230004000105ff")])
        );
    }

    #[test]
    fn dates_a_live_heart_rate_by_the_clock() {
        let progress = live_progress(streaming(), notified(LIVE_RESULT));

        assert_eq!(
            progress.map(|progress| progress.samples).ok(),
            Some(vec![Sample {
                start: session_clock(),
                end: session_clock(),
                measurement: Measurement::HeartRate { bpm: 72 },
            }])
        );
    }

    #[test]
    fn sends_the_stop_once_stopped_while_streaming() {
        let stopped = live_heart_rate_after(plus(streaming(), [watch_ack(6)]))
            .and_then(|mut session| session.stop());

        assert_eq!(
            stopped.map(|progress| progress.requests).ok(),
            Some(vec![write("ab00000902df0007050023000400000500")])
        );
    }

    #[test]
    fn finishes_once_the_watch_acknowledges_the_stop() {
        let mut session = live_heart_rate_after(plus(streaming(), [watch_ack(6)]))
            .expect("the handshake goes through");
        session.stop().expect("the stop goes out");

        assert_eq!(
            session
                .handle(watch_ack(7))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_before_streaming() {
        let stopped = live_heart_rate_after(connecting()).and_then(|mut session| session.stop());

        assert_eq!(stopped.map(|progress| progress.finished).ok(), Some(true));
    }

    #[test]
    fn refuses_a_live_measurement_fitcloud_cannot_stream() {
        let live = LiveSettings {
            measurement: LiveMeasurement::Activity,
            clock: session_clock,
        };

        assert_eq!(
            FitCloudSession::live(config(AuthMode::Login), live).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Activity))
        );
    }

    const CONFIG_WITH_TEMPERATURE_AND_STRESS: &str = concat!(
        "ab00002e0384000202002100291127000000000000000024000000000000000000",
        "000000000000000000000000000000000000000000",
    );
    const CONFIG_WITH_TEMPERATURE_ONLY: &str = concat!(
        "ab00002ed185000202002100291127000000000000000004000000000000000000",
        "000000000000000000000000000000000000000000",
    );
    const STRESS_RESULT: &str = "ab0000163cf7000705002400110000000000000000000000000000000023";
    const TEMPERATURE_RESULT: &str = "ab0000168dbd000705002400110000000000000000000000010db2000000";
    const FAILED_TEMPERATURE_RESULT: &str =
        "ab000016bebd000705002400110000000000000000000000020db2000000";
    const ECG_START_FRAME: &str = "ab000009c71d0006050023000400100101";
    const ECG_STOP_FRAME: &str = "ab000009021c0007050023000400000101";
    const ECG_START_REPLY: &str = "ab0000079cc8000705004100020104";
    const ECG_START_FAILED: &str = "ab0000076cc8000705004100020204";
    const ECG_END: &str = "ab00000f9a180008050041000a00000000000000000000";
    const ECG_CONTINUE: &str = "ab00000f5f490008050041000a01000000000000000000";
    const ECG_PIECE: [u8; 6] = [0x08, 0x00, 0x00, 0x00, 0xFF, 0xFF];

    fn streaming_with(config_frame: &str) -> Vec<Event> {
        plus(
            logged_in(),
            [notified(config_frame), watch_ack(4), watch_ack(5)],
        )
    }

    fn streaming_ecg() -> Vec<Event> {
        plus(
            streaming_with(CONFIG_WITHOUT_FEATURES),
            [watch_ack(6), notified(ECG_START_REPLY)],
        )
    }

    fn live_samples(
        measurement: LiveMeasurement,
        events: Vec<Event>,
        result: &str,
    ) -> Result<Vec<Sample>, SessionError> {
        live_after(measurement, events)?
            .handle(notified(result))
            .map(|progress| progress.samples)
    }

    fn raw_piece() -> Event {
        Event::Notified {
            characteristic: REPLIES,
            value: ECG_PIECE.to_vec(),
        }
    }

    #[test]
    fn dates_a_live_stress_score_by_the_clock() {
        let samples = live_samples(
            LiveMeasurement::Stress,
            streaming_with(CONFIG_WITH_TEMPERATURE_AND_STRESS),
            STRESS_RESULT,
        );

        assert_eq!(
            samples.ok(),
            Some(vec![Sample {
                start: session_clock(),
                end: session_clock(),
                measurement: Measurement::Stress { score: 35 },
            }])
        );
    }

    #[test]
    fn dates_a_live_skin_temperature_by_the_clock() {
        let samples = live_samples(
            LiveMeasurement::SkinTemperature,
            streaming_with(CONFIG_WITH_TEMPERATURE_AND_STRESS),
            TEMPERATURE_RESULT,
        );

        assert_eq!(
            samples.ok(),
            Some(vec![Sample {
                start: session_clock(),
                end: session_clock(),
                measurement: Measurement::SkinTemperature { deci_celsius: 351 },
            }])
        );
    }

    #[test]
    fn fails_a_live_skin_temperature_the_watch_reports_as_failed() {
        let samples = live_samples(
            LiveMeasurement::SkinTemperature,
            streaming_with(CONFIG_WITH_TEMPERATURE_AND_STRESS),
            FAILED_TEMPERATURE_RESULT,
        );

        assert_eq!(
            samples
                .err()
                .and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::TemperatureFailed { status: 2 })
        );
    }

    #[test]
    fn refuses_live_stress_once_the_watch_lacks_feature_13() {
        let started = live_after(
            LiveMeasurement::Stress,
            clock_set_with(CONFIG_WITH_TEMPERATURE_ONLY),
        )
        .and_then(|mut session| session.handle(watch_ack(5)));

        assert_eq!(
            started
                .err()
                .and_then(|error| error.downcast_ref::<UnsupportedMeasurement>().copied()),
            Some(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }

    fn clock_set_with(config_frame: &str) -> Vec<Event> {
        plus(logged_in(), [notified(config_frame), watch_ack(4)])
    }

    #[test]
    fn starts_the_live_ecg_once_the_clock_is_set() {
        let progress = live_after(
            LiveMeasurement::Ecg,
            clock_set_with(CONFIG_WITHOUT_FEATURES),
        )
        .and_then(|mut session| session.handle(watch_ack(5)));

        assert_eq!(
            progress.map(|progress| progress.requests).ok(),
            Some(vec![write(ECG_START_FRAME)])
        );
    }

    #[test]
    fn gives_each_raw_notification_as_an_ecg_piece_at_the_reported_rate() {
        let progress = live_after(LiveMeasurement::Ecg, streaming_ecg())
            .and_then(|mut session| session.handle(raw_piece()));

        assert_eq!(
            progress.map(|progress| progress.ecg_recordings).ok(),
            Some(vec![EcgRecording {
                start: session_clock(),
                sample_rate_hz: 250,
                raw_samples: vec![2_048, 0, 65_535],
                microvolts_per_unit: None,
            }])
        );
    }

    #[test]
    fn acknowledges_the_watchs_end_frame_before_the_ecg_stop() {
        let progress = live_after(LiveMeasurement::Ecg, plus(streaming_ecg(), [raw_piece()]))
            .and_then(|mut session| session.handle(notified(ECG_END)));

        assert_eq!(
            progress.map(|progress| progress.requests).ok(),
            Some(vec![
                Request::Write {
                    characteristic: COMMANDS,
                    value: vec![0xAB, 0x10, 0, 0, 0, 0, 0, 8],
                    with_response: true,
                },
                write(ECG_STOP_FRAME),
            ])
        );
    }

    #[test]
    fn keeps_streaming_when_the_ecg_status_still_says_started() {
        let progress = live_after(LiveMeasurement::Ecg, plus(streaming_ecg(), [raw_piece()]))
            .and_then(|mut session| session.handle(notified(ECG_CONTINUE)));

        assert_eq!(
            progress
                .map(|progress| progress.requests.contains(&write(ECG_STOP_FRAME)))
                .ok(),
            Some(false)
        );
    }

    #[test]
    fn fails_when_the_watch_does_not_start_the_ecg() {
        let progress = live_after(
            LiveMeasurement::Ecg,
            streaming_with(CONFIG_WITHOUT_FEATURES),
        )
        .and_then(|mut session| {
            session.handle(watch_ack(6))?;
            session.handle(notified(ECG_START_FAILED))
        });

        assert_eq!(
            progress
                .err()
                .and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::EcgStartFailed { status: 2 })
        );
    }

    #[test]
    fn sends_the_ecg_stop_once_stopped_while_streaming_the_ecg() {
        let stopped = live_after(LiveMeasurement::Ecg, streaming_ecg())
            .and_then(|mut session| session.stop());

        assert_eq!(
            stopped.map(|progress| progress.requests).ok(),
            Some(vec![write(ECG_STOP_FRAME)])
        );
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        let watch = |label, frame| (label, notified(frame));
        let ack = |label, sequence| (label, watch_ack(sequence));
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![COMMANDS, REPLIES],
                },
            ),
            ("mtu", Event::MtuChanged { mtu: 247 }),
            ("subscribed", Event::Subscribed(REPLIES)),
            ack("login taken", 1),
            watch("login result", LOGIN_RESULT),
            ack("sdk functions taken", 2),
            ack("config query taken", 3),
            watch("config", CONFIG_WITH_HISTORY),
            ack("extra firmware query taken", 4),
            ack("clock taken", 5),
            ack("size query taken", 6),
            watch("size", "ab00000900a90003050006000400000100"),
            ack("steps query taken", 7),
            watch("steps start", "ab0000095fb80004050007000400000014"),
            watch(
                "steps data begins",
                "ab000019a21a000505003000140002357d01e0001e006400fa05dc",
            ),
            watch("steps data ends", "00fa009501f3"),
            watch("steps end", "ab0000095f470006050008000400000014"),
            ack("steps accepted", 8),
            ack("sleep query taken", 9),
            watch("sleep start", "ab00000997f9000705000700040000000b"),
            watch(
                "sleep data",
                "ab000010faae0008050030000b0003357d003c0005020103",
            ),
            watch("sleep end", "ab0000099706000905000800040000000b"),
            ack("sleep accepted", 10),
            ack("heart rate query taken", 11),
            watch("heart rate start", "ab0000095738000a05000700040000000a"),
            watch(
                "heart rate data",
                "ab00000f6174000b050030000a0002357d01e000054800",
            ),
            watch("heart rate end", "ab00000957c7000c05000800040000000a"),
            ack("heart rate accepted", 12),
            ack("measured heart rate query taken", 13),
            watch(
                "measured heart rate start",
                "ab0000099579000d05000700040000000d",
            ),
            watch(
                "measured heart rate data",
                "ab0000126db7000e050030000d0001357d01fe00006afa878f4b",
            ),
            watch(
                "measured heart rate end",
                "ab0000099586000f05000800040000000d",
            ),
            ack("measured heart rate accepted", 14),
            ack("spo2 query taken", 15),
            watch(
                "spo2 in one frame",
                concat!(
                    "ab00001cda1c00100500070004000000093000090001357d01e0003c62",
                    "08000400000009"
                ),
            ),
            ack("spo2 accepted", 16),
            ack("measured spo2 query taken", 17),
            watch("measured spo2 start", "ab00000950b80011050007000400000000"),
            watch("measured spo2 end", "ab00000950470012050008000400000000"),
            ack("measured spo2 accepted", 18),
            ack("blood pressure query taken", 19),
            watch("blood pressure start", "ab0000099439001305000700040000000e"),
            watch(
                "blood pressure data",
                "ab000013c5040014050030000e0003357d01e0000f78500000764c",
            ),
            watch("blood pressure end", "ab00000994c6001505000800040000000e"),
            ack("blood pressure accepted", 20),
            ack("measured blood pressure query taken", 21),
            watch(
                "measured blood pressure start",
                "ab0000095fb80016050007000400000014",
            ),
            watch(
                "measured blood pressure data",
                "ab000019d266001705003000140002357d000000016afa878f78506afa878f0050",
            ),
            watch(
                "measured blood pressure end",
                "ab0000095f470018050008000400000014",
            ),
            ack("measured blood pressure accepted", 22),
            ack("respiration query taken", 23),
            watch("respiration start", "ab00000997f9001905000700040000000b"),
            watch(
                "respiration data",
                "ab000010fe8c001a050030000b0003357d01e00005100011",
            ),
            watch("respiration end", "ab0000099706001b05000800040000000b"),
            ack("respiration accepted", 24),
            ack("temperature query taken", 25),
            watch("temperature start", "ab0000095fb8001c050007000400000014"),
            watch(
                "temperature data",
                "ab0000191ee9001d05003000140003357d01e0000f0d540e4c0d7f000000000e42",
            ),
            watch("temperature end", "ab0000095f47001e050008000400000014"),
            ack("temperature accepted", 26),
            ack("measured temperature query taken", 27),
            watch(
                "measured temperature start",
                "ab0000095ab8001f050007000400000018",
            ),
            watch(
                "measured temperature data",
                "ab00001d5716002005003000180002357d000000016afa878f0d540e4c6afa878f0d7f0000",
            ),
            watch(
                "measured temperature end",
                "ab0000095a470021050008000400000018",
            ),
            ack("measured temperature accepted", 28),
            ack("stress query taken", 29),
            watch("stress start", "ab00000955b8002205000700040000000c"),
            watch(
                "stress data",
                "ab000011385f0023050030000c0004357d01e0000f23006564",
            ),
            watch("stress end", "ab0000095547002405000800040000000c"),
            ack("stress accepted", 30),
            ack("heart rate list query taken", 31),
            watch("heart rate list", "ab00000ac9d600250200e200056afa88c050"),
            ("last write done", Event::Written(COMMANDS)),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        converse_with(conversation_events())
    }

    fn converse_with(
        events: Vec<(&'static str, Event)>,
    ) -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = FitCloudSession::new(config(AuthMode::Login));
        events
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
        progress_in(converse(), label)
    }

    fn progress_in(
        transcript: Result<Vec<(&'static str, Progress)>, String>,
        label: &str,
    ) -> Option<Progress> {
        transcript
            .ok()?
            .into_iter()
            .find(|(event, _)| *event == label)
            .map(|(_, progress)| progress)
    }

    fn requests_at(label: &str) -> Option<Vec<Request>> {
        progress_after(label).map(|progress| progress.requests)
    }

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    fn at(instant: u32, measurement: Measurement) -> Sample {
        sample(instant, instant, measurement)
    }

    #[test]
    fn conversation_asks_the_pending_size_once_the_clock_is_taken() {
        assert_eq!(
            requests_at("clock taken"),
            Some(vec![write("ab00000501dc00060500050000")])
        );
    }

    #[test]
    fn conversation_asks_for_steps_first_when_history_is_pending() {
        assert_eq!(
            requests_at("size"),
            Some(vec![
                write("ab10000000000003"),
                write("ab000006f9c10007050001000101"),
            ])
        );
    }

    #[test]
    fn conversation_waits_for_the_rest_of_a_split_frame() {
        assert_eq!(
            progress_after("steps data begins"),
            Some(Progress::default())
        );
    }

    #[test]
    fn conversation_accepts_a_transfer_whose_total_matches() {
        assert_eq!(
            requests_at("steps end"),
            Some(vec![
                write("ab10000000000006"),
                write("ab000006050a0008050020000100"),
            ])
        );
    }

    #[test]
    fn conversation_asks_for_sleep_once_the_steps_are_accepted() {
        assert_eq!(
            requests_at("steps accepted"),
            Some(vec![write("ab000006f8810009050001000102")])
        );
    }

    #[test]
    fn conversation_takes_a_whole_transfer_from_one_frame() {
        assert_eq!(
            requests_at("spo2 in one frame"),
            Some(vec![
                write("ab10000000000010"),
                write("ab000006050a0010050020000100"),
            ])
        );
    }

    #[test]
    fn conversation_asks_for_blood_pressure_once_the_measured_spo2_is_accepted() {
        assert_eq!(
            requests_at("measured spo2 accepted"),
            Some(vec![write("ab0000063ac00013050001000105")])
        );
    }

    #[test]
    fn conversation_asks_for_measured_blood_pressure_once_the_blood_pressure_is_accepted() {
        assert_eq!(
            requests_at("blood pressure accepted"),
            Some(vec![write("ab0000069ac10015050001000185")])
        );
    }

    #[test]
    fn conversation_asks_for_respiration_once_the_measured_blood_pressure_is_accepted() {
        assert_eq!(
            requests_at("measured blood pressure accepted"),
            Some(vec![write("ab0000063b800017050001000106")])
        );
    }

    #[test]
    fn conversation_asks_for_temperature_once_the_respiration_is_accepted() {
        assert_eq!(
            requests_at("respiration accepted"),
            Some(vec![write("ab00000635c00019050001000111")])
        );
    }

    #[test]
    fn conversation_asks_for_measured_temperature_once_the_temperature_is_accepted() {
        assert_eq!(
            requests_at("temperature accepted"),
            Some(vec![write("ab00000695c1001b050001000191")])
        );
    }

    #[test]
    fn conversation_asks_for_stress_once_the_measured_temperature_is_accepted() {
        assert_eq!(
            requests_at("measured temperature accepted"),
            Some(vec![write("ab0000063480001d050001000112")])
        );
    }

    #[test]
    fn conversation_asks_for_the_heart_rate_list_once_the_stress_is_accepted() {
        assert_eq!(
            requests_at("stress accepted"),
            Some(vec![write("ab000005f629001f0200e10000")])
        );
    }

    #[test]
    fn conversation_acknowledges_the_heart_rate_list_before_finishing() {
        assert_eq!(
            progress_after("heart rate list")
                .map(|progress| (progress.requests, progress.finished)),
            Some((vec![write("ab10000000000025")], false))
        );
    }

    #[test]
    fn conversation_finishes_once_the_last_write_is_done() {
        assert_eq!(
            progress_after("last write done").map(|progress| progress.finished),
            Some(true)
        );
    }

    #[test]
    fn conversation_turns_every_transfer_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let heart_rate = |bpm| Measurement::HeartRate { bpm };
        let spo2 = |percent| Measurement::OxygenSaturation { percent };
        let respiratory_rate =
            |breaths_per_minute| Measurement::RespiratoryRate { breaths_per_minute };
        let stress = |score| Measurement::Stress { score };
        let blood_pressure = |systolic_mmhg, diastolic_mmhg| Measurement::BloodPressure {
            systolic_mmhg,
            diastolic_mmhg,
        };
        let skin_temperature = Measurement::SkinTemperature { deci_celsius: 341 };
        let sleep = Measurement::Sleep;

        assert_eq!(
            samples,
            Ok(vec![
                at(1_795_919_400, Measurement::StepCount(100)),
                at(1_795_919_400, Measurement::Distance { meters: 3 }),
                at(1_795_919_400, Measurement::ActiveEnergy { joules: 6276 }),
                at(1_795_921_200, Measurement::StepCount(250)),
                at(1_795_921_200, Measurement::Distance { meters: 1 }),
                at(1_795_921_200, Measurement::ActiveEnergy { joules: 2088 }),
                sample(1_795_893_900, 1_795_894_200, sleep(SleepStage::Light)),
                sample(1_795_894_200, 1_795_894_500, sleep(SleepStage::Deep)),
                sample(1_795_894_500, 1_795_894_800, sleep(SleepStage::Awake)),
                at(1_795_919_400, heart_rate(72)),
                at(1_795_921_215, heart_rate(75)),
                at(1_795_919_400, spo2(98)),
                at(1_795_919_400, blood_pressure(120, 80)),
                at(1_795_921_200, blood_pressure(118, 76)),
                at(1_795_921_215, blood_pressure(120, 80)),
                at(1_795_919_400, respiratory_rate(16)),
                at(1_795_920_000, respiratory_rate(17)),
                at(1_795_919_400, skin_temperature),
                at(1_795_921_215, skin_temperature),
                at(1_795_919_400, stress(35)),
                at(1_795_922_100, stress(100)),
                at(1_795_921_500, heart_rate(80)),
            ])
        );
    }

    const CONFIG_WITH_ECG: &str = concat!(
        "ab00002e13fc0002020021002911270000000000000000002000000000000000",
        "00000000000000000000000000000000000000000000",
    );

    /// A watch with only the ECG feature: steps and sleep, then the stored ECG streamed raw.
    fn ecg_conversation_events() -> Vec<(&'static str, Event)> {
        let watch = |label, frame| (label, notified(frame));
        let ack = |label, sequence| (label, watch_ack(sequence));
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![COMMANDS, REPLIES],
                },
            ),
            ("mtu", Event::MtuChanged { mtu: 247 }),
            ("subscribed", Event::Subscribed(REPLIES)),
            ack("login taken", 1),
            watch("login result", LOGIN_RESULT),
            ack("sdk functions taken", 2),
            ack("config query taken", 3),
            watch("config", CONFIG_WITH_ECG),
            ack("extra firmware query taken", 4),
            ack("clock taken", 5),
            ack("size query taken", 6),
            watch("size", "ab00000900a90003050006000400000100"),
            ack("sync check taken", 7),
            watch("sync allowed", "ab00000963510004020038000400000000"),
            ack("steps query taken", 8),
            watch("steps start", "ab00000950b80005050007000400000000"),
            watch("steps end", "ab00000950470006050008000400000000"),
            ack("steps accepted", 9),
            ack("sleep query taken", 10),
            watch("sleep start", "ab00000950b80007050007000400000000"),
            watch("sleep end", "ab00000950470008050008000400000000"),
            ack("sleep accepted", 11),
            ack("ecg query taken", 12),
            watch("ecg start", "ab0000099439000905000700040000000e"),
            watch("ecg data begins", "0003357d01fe0004"),
            watch("ecg data ends", "08000000ffff"),
            watch("ecg end", "ab00000994c6000a05000800040000000e"),
            ack("ecg accepted", 13),
        ]
    }

    fn ecg_progress_after(label: &str) -> Option<Progress> {
        progress_in(converse_with(ecg_conversation_events()), label)
    }

    #[test]
    fn ecg_conversation_asks_for_the_stored_ecg_once_the_sleep_is_accepted() {
        assert_eq!(
            ecg_progress_after("sleep accepted").map(|progress| progress.requests),
            Some(vec![write("ab000006fb41000c050001000107")])
        );
    }

    #[test]
    fn ecg_conversation_takes_unframed_notifications_as_stream_data() {
        assert_eq!(
            ["ecg data begins", "ecg data ends"].map(ecg_progress_after),
            [Some(Progress::default()), Some(Progress::default())]
        );
    }

    #[test]
    fn ecg_conversation_accepts_the_stream_once_its_end_frame_arrives() {
        assert_eq!(
            ecg_progress_after("ecg end").map(|progress| progress.requests),
            Some(vec![
                write("ab1000000000000a"),
                write("ab000006050a000d050020000100"),
            ])
        );
    }

    #[test]
    fn ecg_conversation_hands_over_the_stored_recording() {
        let recordings = converse_with(ecg_conversation_events()).map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.ecg_recordings)
                .collect::<Vec<_>>()
        });

        assert_eq!(
            recordings,
            Ok(vec![EcgRecording {
                start: UnixSeconds(1_795_921_200),
                sample_rate_hz: 250,
                raw_samples: vec![2_048, 0, 65_535],
                microvolts_per_unit: None,
            }])
        );
    }

    #[test]
    fn ecg_conversation_finishes_once_the_verdict_is_acknowledged() {
        assert_eq!(
            ecg_progress_after("ecg accepted").map(|progress| progress.finished),
            Some(true)
        );
    }
}
