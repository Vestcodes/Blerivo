use super::Error;
use super::bind::{BindId, BindState, bind_command, decode_bind_state, is_bind_state};
use super::clock::{WallClockSeconds, set_time_command, set_time_zone_command};
use super::device::{
    DeviceInfo, ProtocolVersion, decode_device_info, protocol_version, protocol_version_request,
};
use super::ecg::EcgFrontEnd;
use super::frame::{Frame, FrameAssembler};
use super::link::Link;
use super::stream::{LiveChannel, LiveStream};
use super::sync::{HistoryDays, HistorySync, PhoneClock};
use crate::readings::Sample;
use crate::session::{
    Characteristic, Event, LiveSettings, Progress, Request, SavedState, Session, SessionError,
    TimerId, UnsupportedMeasurement,
};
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
const MILLISECONDS_PER_SECOND: u64 = 1_000;

/// What the phone knows before it connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now; the vendor app sends its offset without daylight saving as the time zone.
    pub offset: UtcOffset,
    /// The id saved when the watch was first bound, read back with `BindId::from_saved_state`.
    pub bind_id: Option<BindId>,
    /// The function bits of the watch's FEEA advertisement, as `identify::parse_moyoung` reads them.
    pub function_bits: Option<u16>,
    pub history_days: HistoryDays,
    /// The ECG chip the vendor catalog names for this model; with it, a watch with FEE8 hands over its stored ECG.
    pub ecg_front_end: Option<EcgFrontEnd>,
}

impl SessionConfig {
    /// The vendor app binds only when the watch advertises function bit 0x0800; a first bind takes the current time.
    fn bind_id_to_send(&self) -> Result<Option<BindId>, Error> {
        let watch_asks = self
            .function_bits
            .is_some_and(|bits| bits & BIND_FUNCTION_BIT != 0);
        match (watch_asks, self.bind_id) {
            (false, _) => Ok(None),
            (true, Some(id)) => Ok(Some(id)),
            (true, None) => self.first_bind_id().map(Some),
        }
    }

    fn first_bind_id(&self) -> Result<BindId, Error> {
        let seconds = self
            .now
            .instant(self.offset)
            .ok_or(Error::ClockOutOfRange)?;
        Ok(BindId::from_bind_time(
            u64::from(seconds.0) * MILLISECONDS_PER_SECOND,
        ))
    }

    fn wall_clock(&self) -> Result<WallClockSeconds, Error> {
        let seconds = self.now.instant(UTC).ok_or(Error::ClockOutOfRange)?;
        Ok(WallClockSeconds(i64::from(seconds.0)))
    }

    fn phone_clock(&self) -> PhoneClock {
        PhoneClock {
            now: self.now,
            offset: self.offset,
        }
    }
}

/// One Moyoung V2 history sync: identify the protocol, bind when asked, set the clock, then pull the history.
pub struct MoyoungSession {
    config: SessionConfig,
    purpose: Purpose,
    replies: FrameAssembler,
    step: Step,
    bound_id: Option<BindId>,
    stored_ecg: Option<EcgFrontEnd>,
    step_counter: Option<Characteristic>,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveStream),
}

enum Step {
    AwaitingServices,
    IdentifyingProtocol(Link),
    ExchangingMtu(Link),
    Binding(Link, BindId),
    Syncing(Link, HistorySync),
    Streaming(Link, LiveStream),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl MoyoungSession {
    pub fn new(config: SessionConfig) -> Self {
        MoyoungSession {
            config,
            purpose: Purpose::History,
            replies: FrameAssembler::default(),
            step: Step::AwaitingServices,
            bound_id: None,
            stored_ecg: None,
            step_counter: None,
        }
    }

    /// Streams one measurement until stopped or, for a spot measurement, until the watch has its result.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let channel = LiveChannel::for_measurement(live.measurement, config.ecg_front_end)?;
        Ok(MoyoungSession {
            purpose: Purpose::Live(LiveStream::new(channel, live.clock)),
            ..Self::new(config)
        })
    }

    fn advance(&mut self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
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
            (
                Step::Syncing(link, mut history),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if is_ecg_stream(characteristic) => {
                history.take_ecg_samples(&value)?;
                unchanged(Step::Syncing(link, history))
            }
            (
                Step::Streaming(link, mut stream),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if is_ecg_stream(characteristic) => {
                let progress = Progress {
                    ecg_recordings: stream.ecg_piece(&value)?.into_iter().collect(),
                    ..Progress::default()
                };
                Ok((Step::Streaming(link, stream), progress))
            }
            (
                Step::Streaming(link, stream),
                Event::Notified {
                    characteristic,
                    value,
                }
                | Event::Read {
                    characteristic,
                    value,
                },
            ) if has_short_uuid(characteristic, STEP_COUNTER) => {
                let progress = Progress {
                    samples: stream.day_totals(&value, self.config.offset)?,
                    ..Progress::default()
                };
                Ok((Step::Streaming(link, stream), progress))
            }
            (Step::Syncing(link, history), Event::TimerFired(timer)) => {
                time_out(link, history, timer)
            }
            (step, _) => unchanged(step),
        }
    }

    /// Only watches with FEE8 send their last stored ECG in a history sync.
    fn connect(&mut self, characteristics: &[Characteristic]) -> Advance {
        for uuid in REQUIRED_CHARACTERISTICS {
            require(characteristics, uuid)?;
        }
        self.stored_ecg = self
            .config
            .ecg_front_end
            .filter(|_| find(characteristics, NEW_ECG_SAMPLES).is_some());
        self.step_counter = find(characteristics, STEP_COUNTER);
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
        match self.config.bind_id_to_send()? {
            Some(id) => Ok((
                Step::Binding(link, id),
                requesting(link.send(bind_command(id))),
            )),
            None => self.set_clock_then_sync(link),
        }
    }

    fn set_clock_then_sync(&self, link: Link) -> Advance {
        let mut requests = link.send(set_time_command(self.config.wall_clock()?)?);
        requests.extend(link.send(set_time_zone_command(self.config.offset)));
        match self.purpose {
            Purpose::History => Ok(self.start_history(link, requests)),
            Purpose::Live(stream) => Ok(self.start_live(link, stream, requests)),
        }
    }

    fn start_history(&self, link: Link, mut requests: Vec<Request>) -> (Step, Progress) {
        let history = HistorySync::new(
            self.config.phone_clock(),
            self.config.history_days,
            self.stored_ecg,
        );
        requests.extend(ask(link, &history));
        (Step::Syncing(link, history), requesting(requests))
    }

    /// The day's totals have no command, so the session reads them once and then waits for the watch's updates.
    fn start_live(
        &self,
        link: Link,
        stream: LiveStream,
        mut requests: Vec<Request>,
    ) -> (Step, Progress) {
        match stream.channel {
            LiveChannel::Activity => requests.extend(self.step_counter.map(Request::Read)),
            channel => requests.extend(
                channel
                    .start_command()
                    .into_iter()
                    .flat_map(|command| link.send(command)),
            ),
        }
        (Step::Streaming(link, stream), requesting(requests))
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
            Step::Binding(link, id) if is_bind_state(frame) => {
                self.bound(link, id, decode_bind_state(&frame.payload)?)
            }
            Step::Syncing(link, history) => take_history_reply(link, history, frame),
            Step::Streaming(link, stream) => take_live_reply(link, stream, frame),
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
    fn bound(&mut self, link: Link, id: BindId, state: BindState) -> Advance {
        match state {
            BindState::Bound => {
                self.bound_id = Some(id);
                self.set_clock_then_sync(link)
            }
            BindState::Refused => Err(Error::BindRefused.into()),
            BindState::Unknown(_) => unchanged(Step::Binding(link, id)),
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

    fn saved_state(&self) -> Option<SavedState> {
        self.bound_id.map(BindId::to_saved_state)
    }

    /// The facts describe no reply to a stop, so the session ends with the stop request.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Streaming(link, stream) = std::mem::replace(&mut self.step, Step::Finished)
        else {
            return Ok(finished());
        };
        Ok(Progress {
            requests: stop_requests(link, stream),
            ..finished()
        })
    }
}

/// A spot measurement ends with its result, and the watch ends an ECG with a 0x6F reply that the phone answers
/// with the stop; other replies are readings or go by unread.
fn take_live_reply(link: Link, stream: LiveStream, frame: &Frame) -> Advance {
    if stream.channel.is_recording_end(frame) {
        let progress = Progress {
            requests: stop_requests(link, stream),
            ..finished()
        };
        return Ok((Step::Finished, progress));
    }
    let samples: Vec<Sample> = stream.reading_sample(frame)?.into_iter().collect();
    if samples.is_empty() || !stream.channel.ends_with_a_reading() {
        let progress = Progress {
            samples,
            ..Progress::default()
        };
        return Ok((Step::Streaming(link, stream), progress));
    }
    Ok((
        Step::Finished,
        Progress {
            samples,
            ..finished()
        },
    ))
}

fn stop_requests(link: Link, stream: LiveStream) -> Vec<Request> {
    stream
        .channel
        .stop_command()
        .into_iter()
        .flat_map(|command| link.send(command))
        .collect()
}

fn take_history_reply(link: Link, mut history: HistorySync, frame: &Frame) -> Advance {
    let readings = history.take(frame)?;
    continue_history(link, history, readings)
}

fn time_out(link: Link, mut history: HistorySync, timer: TimerId) -> Advance {
    let readings = history.time_out(timer);
    continue_history(link, history, readings)
}

/// Hands over what ended the current fetch with the next queries; with nothing ended, the step stays.
fn continue_history(link: Link, history: HistorySync, readings: Option<Progress>) -> Advance {
    let Some(readings) = readings else {
        return unchanged(Step::Syncing(link, history));
    };
    if history.is_done() {
        let progress = Progress {
            finished: true,
            ..readings
        };
        return Ok((Step::Finished, progress));
    }
    let progress = Progress {
        requests: ask(link, &history),
        ..readings
    };
    Ok((Step::Syncing(link, history), progress))
}

/// The current queries, then any timer they start.
fn ask(link: Link, history: &HistorySync) -> Vec<Request> {
    let mut requests = send_all(link, history.queries());
    requests.extend(history.timer());
    requests
}

fn send_all(link: Link, frames: Vec<Vec<u8>>) -> Vec<Request> {
    frames
        .into_iter()
        .flat_map(|frame| link.send(frame))
        .collect()
}

fn is_ecg_stream(characteristic: Characteristic) -> bool {
    has_short_uuid(characteristic, ECG_SAMPLES) || has_short_uuid(characteristic, NEW_ECG_SAMPLES)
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

fn finished() -> Progress {
    Progress {
        finished: true,
        ..Progress::default()
    }
}

#[cfg(test)]
mod tests {
    use super::super::ecg::ecg_stop_command;
    use super::super::frame::{encode_frame, mark_after_mtu_exchange};
    use super::super::live::{dynamic_heart_rate_start, dynamic_heart_rate_stop};
    use super::*;
    use crate::readings::{EcgRecording, Measurement, Sample, SleepStage};
    use crate::session::{LiveMeasurement, Uuid};
    use crate::time::UnixSeconds;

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
        history_days: HistoryDays::new(0),
        ecg_front_end: None,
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
    fn binds_with_the_current_time_when_no_id_is_stored() {
        let (_, progress) = session_after_mtu(BINDING_WATCH);

        assert_eq!(
            first_write(&progress).map(|frame| frame[frame.len() - 6..].to_vec()),
            Some(vec![0x01, 0xA2, 0x25, 0x91, 0x29, 0x40])
        );
    }

    #[test]
    fn keeps_no_state_before_the_watch_accepts_the_bind() {
        let (session, _) = session_after_mtu(BINDING_WATCH);

        assert_eq!(session.saved_state(), None);
    }

    #[test]
    fn saves_the_bind_id_once_the_watch_accepts_it() {
        let (mut session, _) = session_after_mtu(BINDING_WATCH);
        let _ = session.handle(notified(&[0xFE, 0xEA, 0x10, 0x07, 0x87, 0x04, 0x01]));

        assert_eq!(
            session.saved_state(),
            Some(SavedState(vec![0x01, 0x01, 0xA2, 0x25, 0x91, 0x29, 0x40]))
        );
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

    const CONVERSATION: SessionConfig = SessionConfig {
        history_days: HistoryDays::new(1),
        ..BINDING_WATCH
    };
    const RECORD_INSTANT: u32 = 1_795_919_400;

    fn conversation_events() -> Vec<(String, Event)> {
        let reply = |label: &str, value: &[u8]| (label.to_owned(), notified(value));
        let mut events = vec![
            (
                "connected".to_owned(),
                Event::Connected {
                    characteristics: vec![FEE1, FEE2, FEE3, HEART_RATE, MANUFACTURER],
                },
            ),
            ("subscribed".to_owned(), Event::Subscribed(FEE3)),
            ("subscribed".to_owned(), Event::Subscribed(HEART_RATE)),
            ("subscribed".to_owned(), Event::Subscribed(FEE1)),
            (
                "protocol read".to_owned(),
                Event::Read {
                    characteristic: MANUFACTURER,
                    value: b"MOYOUNG-V2".to_vec(),
                },
            ),
            ("written".to_owned(), Event::Written(FEE2)),
            reply(
                "late protocol reply",
                &[
                    0xFE, 0xEA, 0x10, 0x10, 0x5A, 0x00, 0x4D, 0x4F, 0x59, 0x4F, 0x55, 0x4E, 0x47,
                    0x2D, 0x56, 0x32,
                ],
            ),
            ("mtu".to_owned(), Event::MtuChanged { mtu: 247 }),
            ("written".to_owned(), Event::Written(FEE2)),
            reply("bind pending", &[0xFE, 0xEA, 0x10, 0x07, 0x77, 0x04, 0xFF]),
            reply("bound", &[0xFE, 0xEA, 0x10, 0x07, 0x87, 0x04, 0x01]),
            reply(
                "last night start",
                &[0xFE, 0xEA, 0x10, 0x0E, 0x32, 0x01, 0x17, 0x0A],
            ),
            reply("last night end", &[0x02, 0x01, 0x05, 0x00, 0x06, 0x1E]),
            reply(
                "late 0xB6 last night",
                &[0xFE, 0xEA, 0x10, 0x09, 0xB6, 0x01, 0x00, 0x12, 0x14],
            ),
            reply(
                "earlier night",
                &[
                    0xFE, 0xEA, 0x10, 0x0D, 0xB6, 0x01, 0x01, 0x61, 0xA1, 0x02, 0x50, 0x50, 0x00,
                ],
            ),
            reply(
                "yesterday totals",
                &[
                    0xFE, 0xEA, 0x10, 0x0F, 0x33, 0x01, 0x10, 0x27, 0x00, 0xE8, 0x03, 0x00, 0x32,
                    0x00, 0x00,
                ],
            ),
            reply(
                "scheduled 0",
                &[0xFE, 0xEA, 0x10, 0x08, 0x35, 0x00, 0x48, 0x4B],
            ),
            (
                "live heart rate".to_owned(),
                Event::Notified {
                    characteristic: HEART_RATE,
                    value: vec![0x00, 0x48],
                },
            ),
            reply(
                "scheduled 1",
                &[0xFE, 0xEA, 0x10, 0x08, 0x35, 0x01, 0x00, 0x50],
            ),
            reply(
                "scheduled 2",
                &[0xFE, 0xEA, 0x10, 0x08, 0x35, 0x02, 0xC9, 0x3C],
            ),
            reply("scheduled 3", &[0xFE, 0xEA, 0x10, 0x07, 0x35, 0x03, 0x41]),
            reply("ring 0", &[0xFE, 0xEA, 0x10, 0x08, 0x36, 0x00, 0x46, 0x00]),
            reply(
                "dynamic heart rate",
                &[0xFE, 0xEA, 0x10, 0x07, 0x68, 0x48, 0x01],
            ),
        ];
        events.extend((1..20).map(|index| reply("ring", &[0xFE, 0xEA, 0x10, 0x06, 0x36, index])));
        events.extend([
            reply(
                "steps 0",
                &[0xFE, 0xEA, 0x10, 0x0A, 0x59, 0x00, 0x64, 0x00, 0x00, 0x00],
            ),
            reply("steps 1", &[0xFE, 0xEA, 0x10, 0x08, 0x59, 0x01, 0x2C, 0x01]),
            reply("steps 2", &[0xFE, 0xEA, 0x10, 0x08, 0x59, 0x02, 0x32, 0x00]),
            reply("steps 3", &[0xFE, 0xEA, 0x10, 0x06, 0x59, 0x03]),
            reply(
                "heart rate records",
                &[
                    0xFE, 0xEA, 0x10, 0x0C, 0xAB, 0x00, 0x01, 0x48, 0x00, 0x6B, 0x0B, 0x6B,
                ],
            ),
            reply(
                "blood pressure records",
                &[
                    0xFE, 0xEA, 0x10, 0x0D, 0xAB, 0x01, 0x01, 0x78, 0x50, 0x00, 0x6B, 0x0B, 0x6B,
                ],
            ),
            reply(
                "spo2 records",
                &[
                    0xFE, 0xEA, 0x10, 0x0C, 0xAB, 0x02, 0x01, 0x61, 0x00, 0x6B, 0x0B, 0x6B,
                ],
            ),
            reply(
                "hrv support",
                &[0xFE, 0xEA, 0x10, 0x08, 0xB9, 0x16, 0x04, 0x01],
            ),
            reply(
                "hrv records",
                &[
                    0xFE, 0xEA, 0x10, 0x12, 0xB9, 0x16, 0x02, 0x07, 0x30, 0x00, 0x6B, 0x0B, 0x6B,
                    0xFA, 0x00, 0x6B, 0x0B, 0x6B,
                ],
            ),
            reply(
                "stress records",
                &[
                    0xFE, 0xEA, 0x10, 0x12, 0xB9, 0x11, 0x02, 0x07, 0x2D, 0x00, 0x6B, 0x0B, 0x6B,
                    0x00, 0x00, 0x6B, 0x0B, 0x6B,
                ],
            ),
            reply(
                "breath rate records",
                &[
                    0xFE, 0xEA, 0x10, 0x0D, 0xB9, 0x1A, 0x02, 0x07, 0x10, 0x00, 0x6B, 0x0B, 0x6B,
                ],
            ),
            reply(
                "scheduled temperature state",
                &[0xFE, 0xEA, 0x10, 0x07, 0x3B, 0x03, 0x01],
            ),
            reply(
                "scheduled temperature 0",
                &[
                    0xFE, 0xEA, 0x10, 0x0B, 0x3B, 0x04, 0x00, 0x6D, 0x01, 0x6E, 0x01,
                ],
            ),
        ]);
        events
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(String, Progress)>, String> {
        converse_with(CONVERSATION, conversation_events())
    }

    fn converse_with(
        config: SessionConfig,
        events: Vec<(String, Event)>,
    ) -> Result<Vec<(String, Progress)>, String> {
        let mut session = MoyoungSession::new(with_bind_id(config));
        events
            .into_iter()
            .map(|(label, event)| {
                session
                    .handle(event)
                    .map(|progress| (label.clone(), progress))
                    .map_err(|error| format!("{label}: {error}"))
            })
            .collect()
    }

    fn progress_after(label: &str) -> Option<Progress> {
        converse()
            .ok()?
            .into_iter()
            .find(|(event, _)| event == label)
            .map(|(_, progress)| progress)
    }

    fn write(value: &[u8]) -> Request {
        Request::Write {
            characteristic: FEE2,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn without_timer(requests: Vec<Request>) -> Vec<Request> {
        requests
            .into_iter()
            .filter(|request| !matches!(request, Request::StartTimer { .. }))
            .collect()
    }

    fn reply_timer(steps_passed: u32) -> Request {
        Request::StartTimer {
            id: TimerId(steps_passed),
            milliseconds: 5_000,
        }
    }

    fn pause(milliseconds: u32) -> Request {
        Request::Pause { milliseconds }
    }

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    #[test]
    fn conversation_opens_with_the_subscriptions_and_both_protocol_queries() {
        assert_eq!(
            progress_after("connected").map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(FEE3),
                Request::Subscribe(HEART_RATE),
                Request::Subscribe(FEE1),
                pause(300),
                Request::Read(MANUFACTURER),
                write(&PROTOCOL_VERSION_QUERY),
                pause(200),
            ])
        );
    }

    #[test]
    fn conversation_binds_once_the_mtu_is_known() {
        assert_eq!(
            progress_after("mtu").map(|progress| progress.requests),
            Some(vec![
                write(&[
                    0xFE, 0xEA, 0x20, 0x0C, 0x77, 0x04, 0x01, 0xA2, 0x26, 0xBF, 0x49, 0x7B
                ]),
                pause(200),
            ])
        );
    }

    #[test]
    fn conversation_sets_the_clock_then_asks_for_last_night_once_bound() {
        assert_eq!(
            progress_after("bound").map(|progress| progress.requests),
            Some(vec![
                write(&SET_TIME_AFTER_MTU),
                pause(200),
                write(&[
                    0xFE, 0xEA, 0x20, 0x0B, 0xBB, 0x07, 0x00, 0x58, 0x4D, 0x00, 0x00
                ]),
                pause(200),
                write(&[0xFE, 0xEA, 0x20, 0x05, 0x32]),
                pause(200),
                write(&[0xFE, 0xEA, 0x20, 0x07, 0xB6, 0x01, 0x00]),
                pause(200),
                reply_timer(0),
            ])
        );
    }

    #[test]
    fn conversation_asks_both_forms_for_the_earlier_night_after_last_night() {
        assert_eq!(
            progress_after("last night end").map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x06, 0x33, 0x03]),
                pause(1_000),
                write(&[0xFE, 0xEA, 0x20, 0x07, 0xB6, 0x01, 0x01]),
                pause(200),
            ])
        );
    }

    #[test]
    fn conversation_asks_both_forms_of_yesterdays_totals_after_the_earlier_night() {
        assert_eq!(
            progress_after("earlier night").map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x06, 0x33, 0x01]),
                pause(1_000),
                write(&[0xFE, 0xEA, 0x20, 0x07, 0xB6, 0x00, 0x01]),
                pause(200),
            ])
        );
    }

    #[test]
    fn conversation_asks_the_scheduled_heart_rate_after_yesterdays_totals() {
        assert_eq!(
            progress_after("yesterday totals").map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x08, 0xB6, 0x02, 0x00, 0x00]),
                pause(200),
                write(&[0xFE, 0xEA, 0x20, 0x06, 0x35, 0x00]),
                pause(500),
            ])
        );
    }

    #[test]
    fn conversation_asks_whether_the_watch_has_hrv_after_the_spo2_records() {
        assert_eq!(
            progress_after("spo2 records").map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x07, 0xB9, 0x16, 0x04]),
                pause(200),
            ])
        );
    }

    #[test]
    fn conversation_asks_for_hrv_records_once_the_watch_has_hrv() {
        assert_eq!(
            progress_after("hrv support").map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x07, 0xB9, 0x16, 0x02]),
                pause(200),
            ])
        );
    }

    #[test]
    fn conversation_asks_for_stress_records_after_the_hrv_records() {
        assert_eq!(
            progress_after("hrv records").map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x07, 0xB9, 0x11, 0x02]),
                pause(200),
            ])
        );
    }

    #[test]
    fn conversation_asks_for_breath_rates_after_the_stress_records() {
        assert_eq!(
            progress_after("stress records").map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x07, 0xB9, 0x1A, 0x02]),
                pause(200),
            ])
        );
    }

    #[test]
    fn conversation_asks_for_the_scheduled_temperature_state_after_the_breath_rates() {
        assert_eq!(
            progress_after("breath rate records").map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x06, 0x3B, 0x03]),
                pause(500)
            ])
        );
    }

    #[test]
    fn conversation_asks_for_this_morning_once_scheduled_temperature_is_on() {
        assert_eq!(
            progress_after("scheduled temperature state")
                .map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x07, 0x3B, 0x04, 0x00]),
                pause(500)
            ])
        );
    }

    #[test]
    fn conversation_keeps_to_the_0x35_form_once_it_answers() {
        assert_eq!(
            progress_after("scheduled 0").map(|progress| without_timer(progress.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x06, 0x35, 0x01]),
                pause(500)
            ])
        );
    }

    #[test]
    fn conversation_ignores_frames_no_step_waits_for() {
        let ignored = [
            "late protocol reply",
            "bind pending",
            "late 0xB6 last night",
            "live heart rate",
            "dynamic heart rate",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_finishes_after_the_scheduled_temperatures() {
        assert_eq!(
            progress_after("scheduled temperature 0")
                .map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn conversation_turns_every_history_reply_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let heart_rate = |bpm| Measurement::HeartRate { bpm };

        assert_eq!(
            samples,
            Ok(vec![
                sample(
                    1_795_887_600,
                    1_795_894_500,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    1_795_894_500,
                    1_795_914_000,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(
                    1_795_799_400,
                    1_795_805_400,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    1_795_805_400,
                    1_795_822_200,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(
                    1_795_804_200,
                    1_795_890_600,
                    Measurement::Distance { meters: 1_000 }
                ),
                sample(
                    1_795_804_200,
                    1_795_890_600,
                    Measurement::ActiveEnergy { joules: 209_200 }
                ),
                sample(1_795_890_600, 1_795_890_900, heart_rate(72)),
                sample(1_795_890_900, 1_795_891_200, heart_rate(75)),
                sample(1_795_891_500, 1_795_891_800, heart_rate(80)),
                sample(1_795_892_100, 1_795_892_400, heart_rate(60)),
                sample(1_795_892_400, 1_795_892_700, heart_rate(65)),
                sample(1_795_890_600, 1_795_890_660, heart_rate(70)),
                sample(1_795_890_600, 1_795_892_400, Measurement::StepCount(100)),
                sample(1_795_892_400, 1_795_894_200, Measurement::StepCount(0)),
                sample(1_795_894_200, 1_795_896_000, Measurement::StepCount(300)),
                sample(1_795_804_200, 1_795_806_000, Measurement::StepCount(50)),
                sample(RECORD_INSTANT, RECORD_INSTANT, heart_rate(72)),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::BloodPressure {
                        systolic_mmhg: 120,
                        diastolic_mmhg: 80
                    }
                ),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::OxygenSaturation { percent: 97 }
                ),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::HeartRateVariability { milliseconds: 48 }
                ),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::Stress { score: 45 }
                ),
                sample(
                    RECORD_INSTANT,
                    RECORD_INSTANT,
                    Measurement::RespiratoryRate {
                        breaths_per_minute: 16
                    }
                ),
                sample(
                    1_795_890_600,
                    1_795_892_400,
                    Measurement::SkinTemperature { deci_celsius: 365 }
                ),
                sample(
                    1_795_892_400,
                    1_795_894_200,
                    Measurement::SkinTemperature { deci_celsius: 366 }
                ),
            ])
        );
    }

    const TI_WATCH: SessionConfig = SessionConfig {
        ecg_front_end: Some(EcgFrontEnd::Ti),
        ..CONVERSATION
    };

    /// The conversation of a watch with FEE7 and FEE8 that hands over its stored ECG before the 30-minute steps.
    fn stored_ecg_events() -> Vec<(String, Event)> {
        let mut events = conversation_events();
        events[0].1 = Event::Connected {
            characteristics: vec![FEE1, FEE2, FEE3, FEE7, FEE8, HEART_RATE, MANUFACTURER],
        };
        let steps_at = events
            .iter()
            .position(|(label, _)| label == "steps 0")
            .unwrap_or(events.len());
        let samples_on = |characteristic, value: &[u8]| Event::Notified {
            characteristic,
            value: value.to_vec(),
        };
        events.splice(
            steps_at..steps_at,
            [
                (
                    "ecg on fee7".to_owned(),
                    samples_on(FEE7, &[0xD4, 0xFE, 0x00, 0x02]),
                ),
                ("ecg on fee8".to_owned(), samples_on(FEE8, &[0x10, 0x00])),
                (
                    "ecg stored".to_owned(),
                    notified(&[0xFE, 0xEA, 0x10, 0x0A, 0x6F, 0x01, 0x00, 0x6B, 0x0B, 0x6B]),
                ),
            ],
        );
        events
    }

    fn requests_after_the_last_ring_part(
        config: SessionConfig,
        events: Vec<(String, Event)>,
    ) -> Option<Vec<Request>> {
        converse_with(config, events)
            .ok()?
            .into_iter()
            .rfind(|(label, _)| label == "ring")
            .map(|(_, progress)| progress.requests)
    }

    fn half_hour_steps_query() -> Vec<Request> {
        vec![write(&[0xFE, 0xEA, 0x20, 0x06, 0x59, 0x00]), pause(200)]
    }

    /// 27 steps pass before it: last night, an earlier night, yesterday's totals, 4 scheduled parts and 20 ring parts.
    const STORED_ECG_TIMER: TimerId = TimerId(27);

    #[test]
    fn asks_for_the_stored_ecg_after_the_ring_on_a_watch_with_fee8_and_starts_its_timer() {
        assert_eq!(
            requests_after_the_last_ring_part(TI_WATCH, stored_ecg_events()),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x06, 0x6F, 0x02]),
                pause(200),
                reply_timer(STORED_ECG_TIMER.0),
            ])
        );
    }

    /// The conversation of a watch with FEE8 that keeps no stored ECG: nothing answers until the timer fires.
    fn empty_watch_events() -> Vec<(String, Event)> {
        let mut events = stored_ecg_events();
        events.retain(|(label, _)| !label.starts_with("ecg"));
        let steps_at = events
            .iter()
            .position(|(label, _)| label == "steps 0")
            .unwrap_or(events.len());
        let timer = ("ecg timer".to_owned(), Event::TimerFired(STORED_ECG_TIMER));
        events.insert(steps_at, timer);
        events
    }

    fn progress_in(
        transcript: Result<Vec<(String, Progress)>, String>,
        label: &str,
    ) -> Option<Progress> {
        transcript
            .ok()?
            .into_iter()
            .find(|(event, _)| event == label)
            .map(|(_, progress)| progress)
    }

    #[test]
    fn asks_for_the_half_hour_steps_when_an_empty_watch_lets_the_timer_fire() {
        let transcript = converse_with(TI_WATCH, empty_watch_events());

        assert_eq!(
            progress_in(transcript, "ecg timer").map(|progress| progress.requests),
            Some([half_hour_steps_query(), vec![reply_timer(28)]].concat())
        );
    }

    #[test]
    fn finishes_the_sync_of_an_empty_watch() {
        let transcript = converse_with(TI_WATCH, empty_watch_events());

        assert_eq!(
            progress_in(transcript, "scheduled temperature 0").map(|progress| progress.finished),
            Some(true)
        );
    }

    #[test]
    fn ignores_the_stored_ecg_timer_once_the_recording_arrived() {
        let mut events = stored_ecg_events();
        let stored_at = events
            .iter()
            .position(|(label, _)| label == "ecg stored")
            .unwrap_or(events.len());
        let late_timer = (
            "late ecg timer".to_owned(),
            Event::TimerFired(STORED_ECG_TIMER),
        );
        events.insert(stored_at + 1, late_timer);

        assert_eq!(
            progress_in(converse_with(TI_WATCH, events), "late ecg timer"),
            Some(Progress::default())
        );
    }

    #[test]
    fn skips_the_stored_ecg_without_fee8() {
        assert_eq!(
            requests_after_the_last_ring_part(TI_WATCH, conversation_events()).map(without_timer),
            Some(half_hour_steps_query())
        );
    }

    #[test]
    fn skips_the_stored_ecg_without_a_front_end() {
        assert_eq!(
            requests_after_the_last_ring_part(CONVERSATION, stored_ecg_events()).map(without_timer),
            Some(half_hour_steps_query())
        );
    }

    #[test]
    fn asks_for_the_half_hour_steps_once_the_stored_ecg_is_in() {
        let transcript = converse_with(TI_WATCH, stored_ecg_events());
        let after_ecg = transcript.ok().and_then(|transcript| {
            transcript
                .into_iter()
                .find(|(label, _)| label == "ecg stored")
                .map(|(_, progress)| progress.requests)
        });

        assert_eq!(
            after_ecg,
            Some([half_hour_steps_query(), vec![reply_timer(28)]].concat())
        );
    }

    #[test]
    fn hands_over_the_stored_ecg_from_both_sample_characteristics() {
        let recordings = converse_with(TI_WATCH, stored_ecg_events()).map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.ecg_recordings)
                .collect::<Vec<_>>()
        });

        assert_eq!(
            recordings,
            Ok(vec![EcgRecording {
                start: UnixSeconds(1_795_910_400),
                sample_rate_hz: 125,
                raw_samples: vec![-300, 512, 16],
                microvolts_per_unit: None,
            }])
        );
    }

    /// What the session did when the timer of the request sent after `last_heard` fired, and at the end, when the
    /// watch stayed silent for the `silent` replies.
    struct SilentConversation {
        on_timer: Progress,
        at_end: Progress,
    }

    fn conversation_with_silence(last_heard: &str, silent: &[&str]) -> Option<SilentConversation> {
        let mut session = MoyoungSession::new(with_bind_id(CONVERSATION));
        let mut on_timer = None;
        let mut at_end = None;
        for (label, event) in conversation_events() {
            if silent.contains(&label.as_str()) {
                continue;
            }
            at_end = session.handle(event).ok();
            if label == last_heard {
                let timer = at_end.as_ref().and_then(started_timer)?;
                on_timer = session.handle(Event::TimerFired(timer)).ok();
                at_end = on_timer.clone();
            }
        }
        Some(SilentConversation {
            on_timer: on_timer?,
            at_end: at_end?,
        })
    }

    fn started_timer(progress: &Progress) -> Option<TimerId> {
        progress.requests.iter().find_map(|request| match request {
            Request::StartTimer { id, .. } => Some(*id),
            _ => None,
        })
    }

    fn finished_when_silent(last_heard: &str, silent: &[&str]) -> Option<bool> {
        conversation_with_silence(last_heard, silent).map(|silence| silence.at_end.finished)
    }

    #[test]
    fn finishes_when_the_watch_never_answers_the_hrv_support_query() {
        assert_eq!(
            finished_when_silent("spo2 records", &["hrv support", "hrv records"]),
            Some(true)
        );
    }

    #[test]
    fn finishes_when_the_watch_never_sends_its_hrv_records() {
        assert_eq!(
            finished_when_silent("hrv support", &["hrv records"]),
            Some(true)
        );
    }

    #[test]
    fn finishes_when_the_watch_never_sends_its_stress_records() {
        assert_eq!(
            finished_when_silent("hrv records", &["stress records"]),
            Some(true)
        );
    }

    #[test]
    fn finishes_when_the_watch_never_sends_its_breath_rate_records() {
        assert_eq!(
            finished_when_silent("stress records", &["breath rate records"]),
            Some(true)
        );
    }

    #[test]
    fn finishes_when_the_watch_never_reports_its_temperature_state() {
        assert_eq!(
            finished_when_silent(
                "breath rate records",
                &["scheduled temperature state", "scheduled temperature 0"]
            ),
            Some(true)
        );
    }

    #[test]
    fn finishes_when_the_watch_never_sends_its_scheduled_temperature() {
        assert_eq!(
            finished_when_silent("scheduled temperature state", &["scheduled temperature 0"]),
            Some(true)
        );
    }

    #[test]
    fn asks_for_stress_once_the_hrv_support_timer_fires() {
        assert_eq!(
            conversation_with_silence("spo2 records", &["hrv support", "hrv records"])
                .map(|silence| without_timer(silence.on_timer.requests)),
            Some(vec![
                write(&[0xFE, 0xEA, 0x20, 0x07, 0xB9, 0x11, 0x02]),
                pause(200),
            ])
        );
    }

    #[test]
    fn ignores_the_timer_of_a_step_the_watch_answered() {
        let mut session = MoyoungSession::new(with_bind_id(CONVERSATION));
        let mut spo2_timer = None;
        let mut after_late_timer = None;
        for (label, event) in conversation_events() {
            let answered_support = label == "hrv support";
            let progress = session.handle(event).ok();
            if label == "spo2 records" {
                spo2_timer = progress.as_ref().and_then(started_timer);
            }
            if answered_support {
                after_late_timer =
                    spo2_timer.and_then(|timer| session.handle(Event::TimerFired(timer)).ok());
            }
        }

        assert_eq!(after_late_timer, Some(Progress::default()));
    }

    const LIVE_WATCH: SessionConfig = SessionConfig {
        function_bits: None,
        ecg_front_end: Some(EcgFrontEnd::Ti),
        ..BINDING_WATCH
    };
    const LIVE_INSTANT: UnixSeconds = UnixSeconds(1_796_000_000);
    const MIDNIGHT_IN_INDIA: UnixSeconds = UnixSeconds(1_795_977_000);

    fn live_clock() -> UnixSeconds {
        LIVE_INSTANT
    }

    fn live_after_mtu(measurement: LiveMeasurement) -> (MoyoungSession, Progress) {
        let live = LiveSettings {
            measurement,
            clock: live_clock,
        };
        let mut session =
            MoyoungSession::live(LIVE_WATCH, live).expect("the watch streams the measurement");
        let _ = session.handle(Event::Connected {
            characteristics: vec![FEE1, FEE2, FEE3, FEE7, MANUFACTURER],
        });
        let _ = session.handle(Event::Read {
            characteristic: MANUFACTURER,
            value: b"MOYOUNG-V2".to_vec(),
        });
        let progress = session.handle(Event::MtuChanged { mtu: 247 });
        (session, progress.unwrap_or_default())
    }

    fn after_reply(measurement: LiveMeasurement, command: u8, payload: &[u8]) -> Progress {
        let (mut session, _) = live_after_mtu(measurement);
        let frame = encode_frame(command, payload).expect("a short payload fits a frame");
        session.handle(notified(&frame)).unwrap_or_default()
    }

    fn sent_after_mtu(frame: Vec<u8>) -> Request {
        write(&mark_after_mtu_exchange(frame))
    }

    fn live_sample(measurement: Measurement) -> Sample {
        Sample {
            start: LIVE_INSTANT,
            end: LIVE_INSTANT,
            measurement,
        }
    }

    #[test]
    fn starts_the_dynamic_heart_rate_once_the_clock_is_set() {
        let (_, progress) = live_after_mtu(LiveMeasurement::HeartRate);

        assert!(
            progress
                .requests
                .contains(&sent_after_mtu(dynamic_heart_rate_start()))
        );
    }

    #[test]
    fn reads_the_day_totals_once_instead_of_starting_a_command() {
        let (_, progress) = live_after_mtu(LiveMeasurement::Activity);

        assert!(progress.requests.contains(&Request::Read(FEE1)));
    }

    #[test]
    fn gives_the_dynamic_heart_rate_from_a_0x68_reply() {
        let progress = after_reply(LiveMeasurement::HeartRate, 0x68, &[72, 0x00]);

        assert_eq!(
            progress.samples,
            vec![live_sample(Measurement::HeartRate { bpm: 72 })]
        );
    }

    #[test]
    fn keeps_streaming_after_a_dynamic_heart_rate() {
        let progress = after_reply(LiveMeasurement::HeartRate, 0x68, &[72, 0x00]);

        assert!(!progress.finished);
    }

    #[test]
    fn finishes_once_the_spo2_result_arrives() {
        let progress = after_reply(LiveMeasurement::OxygenSaturation, 0x6B, &[97]);

        assert!(progress.finished);
    }

    #[test]
    fn keeps_waiting_when_the_spo2_result_is_no_reading() {
        let progress = after_reply(LiveMeasurement::OxygenSaturation, 0x6B, &[0]);

        assert!(!progress.finished);
    }

    #[test]
    fn gives_the_stress_score_of_a_0xb9_reply() {
        let progress = after_reply(LiveMeasurement::Stress, 0xB9, &[0x11, 0x00, 42]);

        assert_eq!(
            progress.samples,
            vec![live_sample(Measurement::Stress { score: 42 })]
        );
    }

    #[test]
    fn sends_the_stop_and_finishes_once_stopped_while_streaming() {
        let (mut session, _) = live_after_mtu(LiveMeasurement::HeartRate);

        assert_eq!(
            session
                .stop()
                .map(|progress| (
                    progress
                        .requests
                        .contains(&sent_after_mtu(dynamic_heart_rate_stop())),
                    progress.finished
                ))
                .ok(),
            Some((true, true))
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_before_streaming() {
        let mut session = connected_session(LIVE_WATCH);

        assert_eq!(
            session.stop().map(|progress| progress.finished).ok(),
            Some(true)
        );
    }

    #[test]
    fn gives_the_day_totals_from_local_midnight_to_now() {
        let (mut session, _) = live_after_mtu(LiveMeasurement::Activity);
        let progress = session
            .handle(Event::Notified {
                characteristic: FEE1,
                value: vec![0xD2, 0x04, 0, 0x84, 0x03, 0, 0x32, 0, 0],
            })
            .unwrap_or_default();

        assert_eq!(
            progress
                .samples
                .first()
                .map(|sample| (sample.start, sample.end)),
            Some((MIDNIGHT_IN_INDIA, LIVE_INSTANT))
        );
    }

    #[test]
    fn ignores_the_day_totals_while_streaming_a_heart_rate() {
        let (mut session, _) = live_after_mtu(LiveMeasurement::HeartRate);
        let progress = session
            .handle(Event::Notified {
                characteristic: FEE1,
                value: vec![0xD2, 0x04, 0, 0x84, 0x03, 0, 0x32, 0, 0],
            })
            .unwrap_or_default();

        assert_eq!(progress.samples, Vec::new());
    }

    #[test]
    fn gives_each_ecg_notification_as_a_recording_from_its_first_piece() {
        let (mut session, _) = live_after_mtu(LiveMeasurement::Ecg);
        let progress = session
            .handle(Event::Notified {
                characteristic: FEE7,
                value: vec![0x01, 0x00, 0xFF, 0xFF],
            })
            .unwrap_or_default();

        assert_eq!(
            progress.ecg_recordings,
            vec![EcgRecording {
                start: LIVE_INSTANT,
                sample_rate_hz: 125,
                raw_samples: vec![1, -1],
                microvolts_per_unit: None,
            }]
        );
    }

    #[test]
    fn sends_the_ecg_stop_and_finishes_when_the_watch_ends_the_recording() {
        let progress = after_reply(LiveMeasurement::Ecg, 0x6F, &[3]);

        assert_eq!(
            (
                progress
                    .requests
                    .contains(&sent_after_mtu(ecg_stop_command())),
                progress.finished
            ),
            (true, true)
        );
    }
}
