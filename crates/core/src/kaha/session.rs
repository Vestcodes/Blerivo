use super::Error;
use super::frame::{Frame, FrameReceiver};
use super::live::{LiveChannel, LiveMoment};
use super::sync::{History, HistoryDays, HistorySync, PhoneClock};
use super::system::{
    check_ack, get_device_time_command, is_clock_ack, is_device_time, is_phone_type_ack,
    set_device_time_command, set_phone_type_command,
};
use crate::readings::Sample;
use crate::session::{
    Characteristic, Clock, Event, LiveSettings, Progress, Request, Session, SessionError,
    UnsupportedMeasurement, Uuid,
};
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
    pub histories: Vec<History>,
    pub history_days: HistoryDays,
}

impl SessionConfig {
    fn phone_clock(&self) -> PhoneClock {
        PhoneClock {
            now: self.now,
            offset: self.offset,
        }
    }
}

/// One KaHa session: exchange the MTU, read and set the clock, announce the phone, then pull the history or
/// stream a live measurement.
pub struct KahaSession {
    config: SessionConfig,
    purpose: Purpose,
    replies: FrameReceiver,
    step: Step,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveStream),
}

/// A live measurement: where its readings come from, and the clock that dates them.
#[derive(Clone, Copy)]
struct LiveStream {
    channel: LiveChannel,
    clock: Clock,
}

enum Step {
    AwaitingServices,
    ExchangingMtu(Link),
    ReadingClock(Link),
    SettingClock(Link),
    AnnouncingPhoneType(Link),
    Syncing(Link, HistorySync),
    Streaming(Link, LiveStream),
    /// Waits until the watch answers the stop.
    Closing(LiveChannel),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl KahaSession {
    pub fn new(config: SessionConfig) -> Self {
        KahaSession {
            config,
            purpose: Purpose::History,
            replies: FrameReceiver::default(),
            step: Step::AwaitingServices,
        }
    }

    /// Streams heart rate, blood pressure, skin temperature or the day's activity totals until stopped.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let stream = LiveStream {
            channel: LiveChannel::try_from(live.measurement)?,
            clock: live.clock,
        };
        Ok(KahaSession {
            purpose: Purpose::Live(stream),
            ..Self::new(config)
        })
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
            Step::AnnouncingPhoneType(link) if is_phone_type_ack(frame) => {
                check_ack(frame)?;
                self.start(link)
            }
            Step::Syncing(link, history) => take_history_reply(link, history, frame),
            Step::Streaming(link, stream) => self.take_live_frame(link, stream, frame),
            Step::Closing(channel) if channel.is_stop_reply(frame) => {
                Ok((Step::Finished, finished()))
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
                Ok((Step::AnnouncingPhoneType(link), requesting(vec![announce])))
            }
            PhoneTypeCommand::Unsupported => self.start(link),
        }
    }

    fn start(&self, link: Link) -> Advance {
        match self.purpose {
            Purpose::History => self.start_history(link),
            Purpose::Live(stream) => {
                let request = link.send(stream.channel.start_request());
                Ok((Step::Streaming(link, stream), requesting(vec![request])))
            }
        }
    }

    fn start_history(&self, link: Link) -> Advance {
        let history = HistorySync::new(
            self.config.phone_clock(),
            self.config.history_days,
            &self.config.histories,
        )?;
        ask_next(link, history, Vec::new())
    }
}

impl KahaSession {
    /// The watch's refusal of the start fails the session; other frames are readings or go by unread.
    fn take_live_frame(&self, link: Link, stream: LiveStream, frame: &Frame) -> Advance {
        if stream.channel.is_start_ack(frame) {
            check_ack(frame)?;
            return unchanged(Step::Streaming(link, stream));
        }
        let moment = LiveMoment {
            now: (stream.clock)(),
            offset: self.config.offset,
        };
        let progress = Progress {
            samples: stream.channel.samples(frame, moment)?,
            ..Progress::default()
        };
        Ok((Step::Streaming(link, stream), progress))
    }
}

impl Session for KahaSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    /// A live measurement closes once the watch answers the stop; anything else ends at once.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Streaming(link, stream) = std::mem::replace(&mut self.step, Step::Finished)
        else {
            return Ok(finished());
        };
        self.step = Step::Closing(stream.channel);
        Ok(requesting(vec![link.send(stream.channel.stop_request())]))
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

fn take_history_reply(link: Link, mut history: HistorySync, frame: &Frame) -> Advance {
    let Some(samples) = history.take(frame)? else {
        return unchanged(Step::Syncing(link, history));
    };
    ask_next(link, history, samples)
}

/// Hands over a reply's samples with the next request, or finishes once every request is answered.
fn ask_next(link: Link, history: HistorySync, samples: Vec<Sample>) -> Advance {
    match history
        .current_request()
        .map(|frame| link.send(frame.to_vec()))
    {
        Some(request) => {
            let progress = Progress {
                samples,
                ..requesting(vec![request])
            };
            Ok((Step::Syncing(link, history), progress))
        }
        None => {
            let progress = Progress {
                samples,
                ..finished()
            };
            Ok((Step::Finished, progress))
        }
    }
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
    use crate::readings::{Measurement, SleepStage};
    use crate::session::LiveMeasurement;
    use crate::time::UnixSeconds;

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
        histories: Vec::new(),
        history_days: HistoryDays::new(0),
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
    fn asks_for_history_on_the_clock_ack_when_the_watch_takes_no_phone_type() {
        let config = SessionConfig {
            phone_type_command: PhoneTypeCommand::Unsupported,
            histories: vec![History::Steps],
            ..ANNOUNCING_WATCH
        };
        let mut session = session_setting_clock(config);

        assert_eq!(
            requests_after(&mut session, notified(&CLOCK_ACCEPTED)),
            Some(vec![write(&[0x01, 0x06, 0x07, 0x00, 0x00, 0x00, 0x0A])])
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

    const PHONE_TYPE_ACCEPTED: [u8; 5] = [0x80, 0x86, 0x05, 0x00, 0x01];
    const STEPS_YESTERDAY_FIRST_PACKET: [u8; 16] = [
        0x7F, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x81, 0x06, 0x12, 0x00, 0x64, 0x00, 0xFF,
        0xFF,
    ];
    const STEPS_YESTERDAY_LAST_PACKET: [u8; 6] = [0x7F, 0x00, 0x01, 0x00, 0xFA, 0x00];
    const MULTIPACKET_HEADER_LENGTH: u16 = 12;
    const FIRST_PACKET_SLEEP_BYTES: usize = 170;

    fn conversation_config() -> SessionConfig {
        SessionConfig {
            histories: vec![
                History::Calories,
                History::Distance,
                History::Stress,
                History::Spo2,
                History::SkinTemperature,
                History::HeartRate,
                History::Sleep,
                History::Steps,
            ],
            history_days: HistoryDays::new(1),
            ..ANNOUNCING_WATCH
        }
    }

    /// A `7f` reply in two packets, laid out as the facts' multipacket frame.
    fn multipacket(class: u8, command: u8, payload: &[u8], first_length: usize) -> [Vec<u8>; 2] {
        let total_length = payload.len() as u16 + MULTIPACKET_HEADER_LENGTH;
        let mut first = vec![
            0x7F, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, class, command,
        ];
        first.extend(total_length.to_le_bytes());
        first.extend(&payload[..first_length]);
        let mut last = vec![0x7F, 0x00, 0x01, 0x00];
        last.extend(&payload[first_length..]);
        [first, last]
    }

    /// Noon to 23:00 awake, 23:00 light, midnight deep.
    fn night_before_yesterday() -> [Vec<u8>; 2] {
        let mut payload = vec![0x00; 11 * 15];
        payload.extend([0b0101_0101; 15]);
        payload.extend([0b1010_1010; 15]);
        multipacket(0x81, 0x0C, &payload, FIRST_PACKET_SLEEP_BYTES)
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        let [sleep_first_packet, sleep_last_packet] = night_before_yesterday();
        let mut awake_last_night = vec![0x81, 0x0C, 0x13, 0x00];
        awake_last_night.extend([0x00; 15]);
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![BATTERY_LEVEL, WRITE, NOTIFY],
                },
            ),
            ("mtu", Event::MtuChanged { mtu: 185 }),
            ("subscribed", Event::Subscribed(NOTIFY)),
            ("clock read written", Event::Written(WRITE)),
            ("device time", notified(&DEVICE_TIME_REPLY)),
            ("clock accepted", notified(&CLOCK_ACCEPTED)),
            ("phone type accepted", notified(&PHONE_TYPE_ACCEPTED)),
            (
                "steps yesterday first packet",
                notified(&STEPS_YESTERDAY_FIRST_PACKET),
            ),
            ("live health", notified(&LIVE_HEALTH)),
            (
                "steps yesterday last packet",
                notified(&STEPS_YESTERDAY_LAST_PACKET),
            ),
            ("late phone type ack", notified(&PHONE_TYPE_ACCEPTED)),
            (
                "steps today",
                notified(&[0x81, 0x06, 0x06, 0x00, 0x0A, 0x00]),
            ),
            ("sleep first packet", notified(&sleep_first_packet)),
            ("sleep last packet", notified(&sleep_last_packet)),
            ("awake last night", notified(&awake_last_night)),
            (
                "heart rate yesterday",
                notified(&[
                    0x81, 0x02, 0x10, 0x00, 0x48, 0x50, 0x78, 0x00, 0xFF, 0xFF, 0xFF, 0x00, 0x50,
                    0xFF, 0xFF, 0x00,
                ]),
            ),
            (
                "heart rate today",
                notified(&[0x81, 0x02, 0x08, 0x00, 0x41, 0xFF, 0xFF, 0x00]),
            ),
            (
                "temperature yesterday",
                notified(&[0x81, 0x05, 0x06, 0x00, 0x56, 0x01]),
            ),
            (
                "temperature today",
                notified(&[0x81, 0x05, 0x06, 0x00, 0xFF, 0xFF]),
            ),
            (
                "spo2 yesterday",
                notified(&[0x81, 0x26, 0x07, 0x00, 0x61, 0xFF, 0x5F]),
            ),
            ("spo2 today", notified(&[0x81, 0x26, 0x05, 0x00, 0x62])),
            (
                "stress yesterday",
                notified(&[
                    0x81, 0xAA, 0x28, 0x00, 0x40, 0x01, 0x91, 0x02, 0xC6, 0x11, 0x02, 0x34, 0x12,
                    0xB8, 0x0B, 0x03, 0x34, 0x12, 0xFF, 0xFF, 0x01, 0x34, 0x12, 0xB8, 0x0B, 0x01,
                    0x20, 0x03, 0xFF, 0xFF, 0x01, 0x34, 0x12, 0x11, 0x27, 0x00, 0x00, 0x00, 0xB8,
                    0x0B,
                ]),
            ),
            (
                "stress today",
                notified(&[0x81, 0xAA, 0x0A, 0x00, 0x40, 0x01, 0xFF, 0xFF, 0x34, 0x08]),
            ),
            (
                "distance yesterday",
                notified(&[
                    0x81, 0x2D, 0x0E, 0x00, 0x3C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x50, 0x9A,
                    0x44,
                ]),
            ),
            (
                "distance today",
                notified(&[0x81, 0x2D, 0x0A, 0x00, 0xD0, 0x02, 0x00, 0x00, 0x48, 0x44]),
            ),
            (
                "calories yesterday",
                notified(&[0x81, 0x2E, 0x0A, 0x00, 0x3C, 0x00, 0x00, 0x00, 0x48, 0x41]),
            ),
            (
                "calories today",
                notified(&[0x81, 0x2E, 0x0A, 0x00, 0x3C, 0x00, 0x00, 0x00, 0x80, 0x3E]),
            ),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = KahaSession::new(conversation_config());
        conversation_events()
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
        converse()
            .ok()?
            .into_iter()
            .find(|(event, _)| *event == label)
            .map(|(_, progress)| progress)
    }

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    #[test]
    fn conversation_writes_one_request_per_reply_in_the_vendor_order() {
        let writes = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.requests)
                .filter_map(|request| match request {
                    Request::Write { value, .. } => Some(value),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });

        assert_eq!(
            writes,
            Ok(vec![
                GET_DEVICE_TIME.to_vec(),
                SET_DEVICE_TIME.to_vec(),
                SET_PHONE_TYPE.to_vec(),
                vec![0x01, 0x06, 0x07, 0x00, 0x01, 0x00, 0x17],
                vec![0x01, 0x06, 0x07, 0x00, 0x00, 0x00, 0x0A],
                vec![0x01, 0x0C, 0x07, 0x00, 0x01, 0x0C, 0x0B],
                vec![0x01, 0x0C, 0x07, 0x00, 0x00, 0x0C, 0x0A],
                vec![0x01, 0x02, 0x07, 0x00, 0x01, 0x00, 0x17],
                vec![0x01, 0x02, 0x07, 0x00, 0x00, 0x00, 0x0A],
                vec![0x01, 0x05, 0x07, 0x00, 0x01, 0x00, 0x17],
                vec![0x01, 0x05, 0x07, 0x00, 0x00, 0x00, 0x0A],
                vec![0x01, 0x26, 0x07, 0x00, 0x01, 0x00, 0x17],
                vec![0x01, 0x26, 0x07, 0x00, 0x00, 0x00, 0x0A],
                vec![0x01, 0xAA, 0x08, 0x00, 0x40, 0x01, 0x00, 0x17],
                vec![0x01, 0xAA, 0x08, 0x00, 0x40, 0x00, 0x00, 0x0A],
                vec![0x01, 0x2D, 0x05, 0x00, 0x01],
                vec![0x01, 0x2D, 0x05, 0x00, 0x00],
                vec![0x01, 0x2E, 0x05, 0x00, 0x01],
                vec![0x01, 0x2E, 0x05, 0x00, 0x00],
            ])
        );
    }

    #[test]
    fn conversation_ignores_frames_no_step_waits_for() {
        let ignored = [
            "subscribed",
            "clock read written",
            "steps yesterday first packet",
            "live health",
            "late phone type ack",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_finishes_after_todays_calories() {
        assert_eq!(
            progress_after("calories today").map(|progress| (progress.requests, progress.finished)),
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
        let spo2 = |percent| Measurement::OxygenSaturation { percent };
        let stress = |score| Measurement::Stress { score };
        let hrv = |milliseconds| Measurement::HeartRateVariability { milliseconds };
        let blood_pressure = Measurement::BloodPressure {
            systolic_mmhg: 120,
            diastolic_mmhg: 80,
        };

        assert_eq!(
            samples,
            Ok(vec![
                sample(1_795_804_200, 1_795_804_500, Measurement::StepCount(100)),
                sample(1_795_804_800, 1_795_805_100, Measurement::StepCount(250)),
                sample(1_795_890_600, 1_795_890_900, Measurement::StepCount(10)),
                sample(
                    1_795_800_600,
                    1_795_804_200,
                    Measurement::Sleep(SleepStage::Light)
                ),
                sample(
                    1_795_804_200,
                    1_795_807_800,
                    Measurement::Sleep(SleepStage::Deep)
                ),
                sample(1_795_804_200, 1_795_804_500, heart_rate(72)),
                sample(1_795_804_800, 1_795_805_100, heart_rate(80)),
                sample(1_795_804_200, 1_795_804_500, blood_pressure),
                sample(1_795_890_600, 1_795_890_900, heart_rate(65)),
                sample(
                    1_795_804_200,
                    1_795_804_500,
                    Measurement::SkinTemperature { deci_celsius: 342 }
                ),
                sample(1_795_804_200, 1_795_804_500, spo2(97)),
                sample(1_795_804_800, 1_795_805_100, spo2(95)),
                sample(1_795_890_600, 1_795_890_900, spo2(98)),
                sample(1_795_804_200, 1_795_805_100, stress(46)),
                sample(1_795_806_900, 1_795_807_800, stress(30)),
                sample(1_795_804_200, 1_795_805_100, hrv(50)),
                sample(1_795_807_800, 1_795_808_700, hrv(78)),
                sample(1_795_890_600, 1_795_891_500, stress(21)),
                sample(
                    1_795_807_800,
                    1_795_811_400,
                    Measurement::Distance { meters: 1_234 }
                ),
                sample(
                    1_795_890_600,
                    1_795_933_800,
                    Measurement::Distance { meters: 800 }
                ),
                sample(
                    1_795_804_200,
                    1_795_807_800,
                    Measurement::ActiveEnergy { joules: 52_300 }
                ),
                sample(
                    1_795_890_600,
                    1_795_894_200,
                    Measurement::ActiveEnergy { joules: 1_046 }
                ),
            ])
        );
    }
    const HEART_RATE_START: [u8; 5] = [0x01, 0x85, 0x05, 0x00, 0x01];
    const HEART_RATE_STOP: [u8; 5] = [0x01, 0x85, 0x05, 0x00, 0x02];
    const HEART_RATE_START_ACK: [u8; 5] = [0x81, 0x85, 0x05, 0x00, 0x01];
    const HEART_RATE_START_REFUSED: [u8; 5] = [0x81, 0x85, 0x05, 0x00, 0x00];
    const LIVE_VITALS: [u8; 9] = [0x06, 0x80, 0x09, 0x00, 0x48, 0x50, 0x78, 0x00, 0x00];
    const TEMPERATURE_REPLY: [u8; 10] =
        [0x81, 0x1B, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x5F, 0x01];
    const LIVE_STEPS: [u8; 16] = [
        0x06, 0x81, 0x10, 0x00, 0xD2, 0x04, 0x00, 0x00, 0x00, 0x00, 0x61, 0x44, 0x00, 0x00, 0x49,
        0x42,
    ];

    fn session_clock() -> UnixSeconds {
        UnixSeconds(1_796_000_000)
    }

    fn handshake() -> Vec<Event> {
        vec![
            Event::Connected {
                characteristics: vec![WRITE, NOTIFY],
            },
            Event::MtuChanged { mtu: 185 },
            notified(&DEVICE_TIME_REPLY),
            notified(&CLOCK_ACCEPTED),
        ]
    }

    /// Plays the events on a live session of `measurement` and hands back the session.
    fn live_after(
        measurement: LiveMeasurement,
        events: Vec<Event>,
    ) -> Result<KahaSession, SessionError> {
        let live = LiveSettings {
            measurement,
            clock: session_clock,
        };
        let mut session = KahaSession::live(ANNOUNCING_WATCH, live)?;
        for event in events {
            session.handle(event)?;
        }
        Ok(session)
    }

    fn streaming(measurement: LiveMeasurement) -> Result<KahaSession, SessionError> {
        let mut events = handshake();
        events.push(notified(&PHONE_TYPE_ACCEPTED));
        live_after(measurement, events)
    }

    #[test]
    fn starts_the_live_heart_rate_once_the_phone_type_is_accepted() {
        let progress = live_after(LiveMeasurement::HeartRate, handshake())
            .and_then(|mut session| session.handle(notified(&PHONE_TYPE_ACCEPTED)));

        assert_eq!(
            progress.map(|progress| progress.requests).ok(),
            Some(vec![write(&HEART_RATE_START)])
        );
    }

    #[test]
    fn dates_a_live_heart_rate_by_the_clock() {
        let samples = streaming(LiveMeasurement::HeartRate)
            .and_then(|mut session| session.handle(notified(&LIVE_VITALS)))
            .map(|progress| progress.samples);

        assert_eq!(
            samples.ok(),
            Some(vec![Sample {
                start: session_clock(),
                end: session_clock(),
                measurement: Measurement::HeartRate { bpm: 72 },
            }])
        );
    }

    #[test]
    fn gives_no_reading_for_the_start_ack() {
        let progress = streaming(LiveMeasurement::HeartRate)
            .and_then(|mut session| session.handle(notified(&HEART_RATE_START_ACK)));

        assert_eq!(
            progress.map(|progress| progress.samples).ok(),
            Some(Vec::new())
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_live_start() {
        let progress = streaming(LiveMeasurement::HeartRate)
            .and_then(|mut session| session.handle(notified(&HEART_RATE_START_REFUSED)));

        assert_eq!(
            kaha_error(progress),
            Some(Error::CommandRefused {
                command: 0x85,
                status: 0
            })
        );
    }

    #[test]
    fn gives_the_skin_temperature_from_the_control_reply() {
        let samples = streaming(LiveMeasurement::SkinTemperature)
            .and_then(|mut session| session.handle(notified(&TEMPERATURE_REPLY)))
            .map(|progress| progress.samples);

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
    fn gives_the_day_totals_from_local_midnight_to_now() {
        let samples = streaming(LiveMeasurement::Activity)
            .and_then(|mut session| session.handle(notified(&LIVE_STEPS)))
            .map(|progress| progress.samples);

        assert_eq!(
            samples.ok(),
            Some(vec![
                Sample {
                    start: UnixSeconds(1_795_977_000),
                    end: session_clock(),
                    measurement: Measurement::StepCount(1_234),
                },
                Sample {
                    start: UnixSeconds(1_795_977_000),
                    end: session_clock(),
                    measurement: Measurement::Distance { meters: 900 },
                },
                Sample {
                    start: UnixSeconds(1_795_977_000),
                    end: session_clock(),
                    measurement: Measurement::ActiveEnergy { joules: 210_246 },
                },
            ])
        );
    }

    #[test]
    fn sends_the_stop_once_stopped_while_streaming() {
        let stopped = streaming(LiveMeasurement::HeartRate).and_then(|mut session| session.stop());

        assert_eq!(
            stopped.map(|progress| progress.requests).ok(),
            Some(vec![write(&HEART_RATE_STOP)])
        );
    }

    #[test]
    fn finishes_once_the_watch_answers_the_stop() {
        let mut session =
            streaming(LiveMeasurement::HeartRate).expect("the handshake goes through");
        session.stop().expect("the stop goes out");

        assert_eq!(
            session
                .handle(notified(&HEART_RATE_START_ACK))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn stays_open_until_the_watch_answers_the_stop() {
        let mut session =
            streaming(LiveMeasurement::HeartRate).expect("the handshake goes through");
        let stopped = session.stop().expect("the stop goes out");

        assert!(!stopped.finished);
    }

    #[test]
    fn finishes_at_once_when_stopped_before_streaming() {
        let stopped = live_after(LiveMeasurement::HeartRate, handshake())
            .and_then(|mut session| session.stop());

        assert_eq!(stopped.map(|progress| progress.finished).ok(), Some(true));
    }

    #[test]
    fn refuses_a_live_measurement_kaha_cannot_stream() {
        let live = LiveSettings {
            measurement: LiveMeasurement::Ecg,
            clock: session_clock,
        };

        assert_eq!(
            KahaSession::live(ANNOUNCING_WATCH, live).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Ecg))
        );
    }
}
