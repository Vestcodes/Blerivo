use super::Error;
use super::commands::{
    HourFormat, TimeAck, band_info_request, battery_request, decode_time_ack,
    heart_rate_switch_request, set_local_time_command, set_phone_os_command, set_utc_time_command,
    sleep_token_request,
};
use super::frame::{Frame, decode_frame};
use super::history::{HistoryKind, history_request};
use super::link::Link;
use super::live::LiveStream;
use super::sync::{HistorySync, PhoneClock, quiet_window};
use crate::session::{
    Characteristic, Event, LiveSettings, Progress, Request, Session, SessionError,
    UnsupportedMeasurement, Uuid,
};
use crate::time::{LocalDateTime, UnixSeconds, UtcOffset};

const VENDOR_BASE_UUID: u128 = 0x0000_0000_BDA5_4672_84FF_AB1F_98E3_49B6;
const SHORT_UUID_SHIFT: u32 = 96;
const REPLIES: u16 = 0x1214;
const COMMANDS: u16 = 0x1215;
const HISTORY: u16 = 0x1216;
const NOTIFICATION_SPACING_MS: u32 = 500;
const MTU_AFTER_SUBSCRIBING_MS: u32 = 1_000;
const REQUESTED_MTU: u16 = 230;

/// The device type the watch's QR code names; it decides the clock and whether the watch streams history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceType {
    /// Type 8; the vendor app connects only once the system has bonded it.
    C16,
    /// Type 9.
    N02,
    /// Type 10: keeps local standard time and syncs only a daily summary, which has no time to place samples.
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

    fn history_request(self) -> Option<Vec<u8>> {
        match self {
            DeviceType::C16 | DeviceType::N02 => Some(history_request(HistoryKind::All)),
            DeviceType::C16T { .. } => None,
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

    fn phone_clock(&self) -> PhoneClock {
        PhoneClock {
            now: self.now,
            offset: self.offset,
        }
    }
}

/// One Wiiteer V1 sync: raise the MTU, send the handshake, set the clock, then take the history the watch streams.
/// A live session sets the clock, then streams one measurement instead.
pub struct WiiteerSession {
    config: SessionConfig,
    purpose: Purpose,
    step: Step,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveStream),
}

enum Step {
    AwaitingServices,
    ExchangingMtu(Link),
    Handshaking(Link),
    SettingClock {
        link: Link,
        set_time: Vec<u8>,
    },
    Listening(Link, HistorySync),
    Streaming(Link, LiveStream),
    /// Waits until the watch reports the heart-rate switch off.
    Closing,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl WiiteerSession {
    pub fn new(config: SessionConfig) -> Self {
        WiiteerSession {
            config,
            purpose: Purpose::History,
            step: Step::AwaitingServices,
        }
    }

    /// Streams heart rate until stopped, or today's running totals once.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let purpose = Purpose::Live(LiveStream::new(live, config.offset)?);
        Ok(WiiteerSession {
            purpose,
            ..Self::new(config)
        })
    }

    fn advance(&self, step: Step, event: Event) -> Advance {
        match (step, event) {
            (Step::Finished, _) => Ok((Step::Finished, finished())),
            (Step::AwaitingServices, Event::Connected { characteristics }) => {
                connect(&characteristics)
            }
            (Step::ExchangingMtu(link), Event::MtuChanged { .. }) => handshake(link),
            (Step::Streaming(link, stream), Event::TimerFired(timer)) => {
                let requests = stream.keep_alive(link, timer);
                Ok((Step::Streaming(link, stream), requesting(requests)))
            }
            (
                Step::Listening(link, sync),
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if is(characteristic, HISTORY) => take_history(link, sync, &value),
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
                self.clock_answered(link, set_time, &reply)
            }
            Step::Listening(link, sync) if reply.answers(&battery_request()) => {
                window_closed(link, sync)
            }
            Step::Streaming(link, stream) => take_live(link, stream, &reply),
            Step::Closing if reply.answers(&heart_rate_switch_request(false)) => {
                Ok((Step::Finished, finished()))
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

    fn clock_answered(&self, link: Link, set_time: Vec<u8>, reply: &Frame) -> Advance {
        match decode_time_ack(&reply.payload)? {
            TimeAck::SendAgain => {
                let requests = link.send(set_time.clone());
                Ok((Step::SettingClock { link, set_time }, requesting(requests)))
            }
            TimeAck::Accepted => self.listen(link),
        }
    }

    fn listen(&self, link: Link) -> Advance {
        if let Purpose::Live(stream) = self.purpose {
            return Ok((
                Step::Streaming(link, stream),
                requesting(stream.start(link)),
            ));
        }
        let Some(history_request) = self.config.device_type.history_request() else {
            return Ok((Step::Finished, finished()));
        };
        let mut requests = link.send_unanswered(sleep_token_request());
        requests.extend(link.send(history_request));
        requests.extend(quiet_window(link));
        let sync = HistorySync::new(self.config.phone_clock());
        Ok((Step::Listening(link, sync), requesting(requests)))
    }
}

impl Session for WiiteerSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    /// A heart-rate measurement closes once the watch has reported the switch off; anything else ends at once.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Streaming(link, stream) = std::mem::replace(&mut self.step, Step::Finished)
        else {
            return Ok(finished());
        };
        let Some(stop_frame) = stream.stop_frame() else {
            return Ok(finished());
        };
        self.step = Step::Closing;
        Ok(requesting(link.send(stop_frame)))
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

fn take_history(link: Link, mut sync: HistorySync, notification: &[u8]) -> Advance {
    let samples = sync.take(notification)?;
    let progress = Progress {
        samples,
        ..Progress::default()
    };
    Ok((Step::Listening(link, sync), progress))
}

fn take_live(link: Link, stream: LiveStream, reply: &Frame) -> Advance {
    let update = stream.take(reply)?;
    let progress = Progress {
        samples: update.samples,
        finished: update.is_final,
        ..Progress::default()
    };
    let step = if update.is_final {
        Step::Finished
    } else {
        Step::Streaming(link, stream)
    };
    Ok((step, progress))
}

fn window_closed(link: Link, sync: HistorySync) -> Advance {
    match sync.after_window() {
        Some(sync) => Ok((Step::Listening(link, sync), requesting(quiet_window(link)))),
        None => Ok((Step::Finished, finished())),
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
    use crate::readings::{Measurement, Sample, SleepStage};
    use crate::session::{LiveMeasurement, TimerId};
    use crate::time::UnixSeconds;
    use crate::wiiteer::encode_frame;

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
    fn finishes_a_c16_t_once_it_takes_the_clock() {
        let mut session = session_after_handshake(config(DeviceType::C16T {
            standard_offset: INDIA,
        }));
        let _ = session.handle(reply(&PHONE_STATE_READY));

        assert_eq!(
            session
                .handle(reply(&TIME_TAKEN))
                .ok()
                .map(|progress| progress.finished),
            Some(true)
        );
    }

    const LIVE_CLOCK_SECONDS: u32 = 1_796_000_000;
    const LOCAL_MIDNIGHT_SECONDS: u32 = 1_795_977_000;
    const HEART_RATE_ON: [u8; 6] = [0x00, 0x02, 0x14, 0x01, 0x16, 0xFC];
    const HEART_RATE_OFF: [u8; 6] = [0x00, 0x02, 0x14, 0x00, 0x06, 0xDD];
    const KEEP_ALIVE: TimerId = TimerId(1);

    fn live_clock() -> UnixSeconds {
        UnixSeconds(LIVE_CLOCK_SECONDS)
    }

    fn live_session(
        measurement: LiveMeasurement,
        device_type: DeviceType,
    ) -> Result<WiiteerSession, UnsupportedMeasurement> {
        let live = LiveSettings {
            measurement,
            clock: live_clock,
        };
        WiiteerSession::live(config(device_type), live)
    }

    /// Plays the handshake up to the watch taking the clock; hands back the session and what that asked for.
    fn start_live(
        measurement: LiveMeasurement,
        device_type: DeviceType,
    ) -> (WiiteerSession, Progress) {
        let mut session = live_session(measurement, device_type).expect("a supported measurement");
        for event in [
            connected(),
            Event::MtuChanged { mtu: 230 },
            reply(&PHONE_STATE_READY),
        ] {
            session.handle(event).expect("the handshake goes through");
        }
        let progress = session
            .handle(reply(&TIME_TAKEN))
            .expect("the clock is taken");
        (session, progress)
    }

    fn streaming(measurement: LiveMeasurement) -> WiiteerSession {
        start_live(measurement, DeviceType::N02).0
    }

    fn live_reading(command: u8, payload: &[u8]) -> Event {
        notified(C1214, command, payload)
    }

    fn live_heart_rate(bpm: u8) -> Event {
        live_reading(0x13, &[bpm])
    }

    fn live_progress(measurement: LiveMeasurement, event: Event) -> Progress {
        streaming(measurement)
            .handle(event)
            .expect("the event is taken")
    }

    fn live_sample(measurement: Measurement) -> Sample {
        Sample {
            start: live_clock(),
            end: live_clock(),
            measurement,
        }
    }

    #[test]
    fn refuses_a_live_measurement_the_watch_cannot_stream() {
        assert_eq!(
            live_session(LiveMeasurement::Stress, DeviceType::N02).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }

    #[test]
    fn switches_heart_rate_on_and_starts_the_keep_alive_once_the_clock_is_taken() {
        assert_eq!(
            start_live(LiveMeasurement::HeartRate, DeviceType::N02)
                .1
                .requests,
            vec![
                Request::Pause { milliseconds: 800 },
                write(&HEART_RATE_ON),
                Request::StartTimer {
                    id: KEEP_ALIVE,
                    milliseconds: 180_000
                },
            ]
        );
    }

    #[test]
    fn streams_heart_rate_from_a_c16_t_without_a_history() {
        let device_type = DeviceType::C16T {
            standard_offset: INDIA,
        };

        assert_eq!(
            start_live(LiveMeasurement::HeartRate, device_type)
                .1
                .requests
                .get(1),
            Some(&write(&HEART_RATE_ON))
        );
    }

    #[test]
    fn dates_a_live_heart_rate_by_the_clock() {
        let progress = live_progress(LiveMeasurement::HeartRate, live_heart_rate(72));

        assert_eq!(
            progress.samples,
            vec![live_sample(Measurement::HeartRate { bpm: 72 })]
        );
    }

    #[test]
    fn keeps_streaming_after_a_live_heart_rate() {
        let progress = live_progress(LiveMeasurement::HeartRate, live_heart_rate(72));

        assert!(!progress.finished);
    }

    #[test]
    fn skips_a_live_heart_rate_of_zero_which_means_no_reading() {
        let progress = live_progress(LiveMeasurement::HeartRate, live_heart_rate(0));

        assert_eq!(progress.samples, Vec::new());
    }

    #[test]
    fn ignores_a_battery_reply_while_streaming() {
        let progress = live_progress(LiveMeasurement::HeartRate, reply(&BATTERY_FULL));

        assert_eq!(progress.samples, Vec::new());
    }

    #[test]
    fn reads_the_battery_and_restarts_the_timer_when_the_keep_alive_fires() {
        let progress = streaming(LiveMeasurement::HeartRate)
            .handle(Event::TimerFired(KEEP_ALIVE))
            .expect("the timer is taken");

        assert_eq!(
            progress.requests,
            vec![
                Request::Pause { milliseconds: 800 },
                write(&BATTERY_REQUEST),
                Request::StartTimer {
                    id: KEEP_ALIVE,
                    milliseconds: 180_000
                },
            ]
        );
    }

    #[test]
    fn ignores_a_timer_that_is_not_the_keep_alive() {
        let progress = streaming(LiveMeasurement::HeartRate)
            .handle(Event::TimerFired(TimerId(9)))
            .expect("the timer is taken");

        assert_eq!(progress.requests, Vec::new());
    }

    #[test]
    fn switches_heart_rate_off_once_stopped_while_streaming() {
        let stopped = streaming(LiveMeasurement::HeartRate).stop();

        assert_eq!(
            stopped.map(|progress| progress.requests).ok(),
            Some(vec![
                Request::Pause { milliseconds: 800 },
                write(&HEART_RATE_OFF)
            ])
        );
    }

    #[test]
    fn finishes_once_the_watch_reports_the_switch_off() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        session.stop().expect("the stop goes out");

        assert_eq!(
            session
                .handle(notified(C1214, 0x14, &[0]))
                .map(|progress| progress.finished)
                .ok(),
            Some(true)
        );
    }

    #[test]
    fn waits_for_the_switch_off_report_after_stopping() {
        let mut session = streaming(LiveMeasurement::HeartRate);
        session.stop().expect("the stop goes out");

        assert_eq!(
            session
                .handle(reply(&BATTERY_FULL))
                .map(|progress| progress.finished)
                .ok(),
            Some(false)
        );
    }

    #[test]
    fn finishes_at_once_when_stopped_before_streaming() {
        let mut session =
            live_session(LiveMeasurement::HeartRate, DeviceType::N02).expect("heart rate streams");

        assert_eq!(
            session.stop().map(|progress| progress.finished).ok(),
            Some(true)
        );
    }

    #[test]
    fn asks_for_the_running_totals_once_the_clock_is_taken() {
        assert_eq!(
            start_live(LiveMeasurement::Activity, DeviceType::N02)
                .1
                .requests,
            vec![
                Request::Pause { milliseconds: 800 },
                write(&[0x00, 0x02, 0x11, 0x00, 0xE3, 0xC2])
            ]
        );
    }

    fn running_totals() -> Event {
        live_reading(
            0x11,
            &[
                0x00, 0x00, 0x1F, 0x40, 0x00, 0x04, 0x93, 0xE0, 0x00, 0x00, 0x17, 0x70,
            ],
        )
    }

    #[test]
    fn covers_the_running_totals_from_local_midnight_to_now() {
        let progress = live_progress(LiveMeasurement::Activity, running_totals());
        let since_midnight = |measurement| Sample {
            start: UnixSeconds(LOCAL_MIDNIGHT_SECONDS),
            end: live_clock(),
            measurement,
        };

        assert_eq!(
            progress.samples,
            vec![
                since_midnight(Measurement::StepCount(8_000)),
                since_midnight(Measurement::Distance { meters: 6_000 }),
                since_midnight(Measurement::ActiveEnergy { joules: 1_255_200 }),
            ]
        );
    }

    #[test]
    fn finishes_once_the_running_totals_arrive() {
        let progress = live_progress(LiveMeasurement::Activity, running_totals());

        assert!(progress.finished);
    }

    #[test]
    fn finishes_at_once_when_stopped_while_waiting_for_the_totals() {
        let stopped = streaming(LiveMeasurement::Activity).stop();

        assert_eq!(stopped.map(|progress| progress.finished).ok(), Some(true));
    }

    #[test]
    fn ignores_live_heart_rate_while_waiting_for_the_totals() {
        let progress = live_progress(LiveMeasurement::Activity, live_heart_rate(72));

        assert_eq!(progress.samples, Vec::new());
    }

    const BATTERY_REQUEST: [u8; 6] = [0x00, 0x02, 0x12, 0x00, 0xBF, 0x37];
    const SLEEP_TOKEN_REQUEST: [u8; 6] = [0x00, 0x02, 0x30, 0x00, 0x9B, 0x51];
    const HISTORY_REQUEST_ALL: [u8; 6] = [0x00, 0x02, 0x28, 0x0D, 0xED, 0x15];

    fn notified(characteristic: Characteristic, command: u8, payload: &[u8]) -> Event {
        Event::Notified {
            characteristic,
            value: encode_frame(command, payload).unwrap_or_default(),
        }
    }

    fn history(payload: &[u8]) -> Event {
        notified(C1216, 0x28, payload)
    }

    fn steps_morning_of_november_28() -> Event {
        let mut payload = vec![0x0A, 1, 26, 11, 28];
        payload.extend([
            0x00, 0x00, 0x04, 0xB0, 0x00, 0x00, 0xAF, 0xC8, 0x00, 0x00, 0x03, 0x84,
        ]);
        payload.extend([0; 120]);
        payload.extend([
            0x00, 0x00, 0x01, 0x2C, 0x00, 0x00, 0x23, 0x28, 0x00, 0x00, 0x00, 0xFA,
        ]);
        history(&payload)
    }

    fn heart_rate_afternoon_of_november_28() -> Event {
        let mut payload = vec![0x0C, 2, 26, 11, 28, 72];
        payload.extend([0; 142]);
        payload.push(80);
        history(&payload)
    }

    fn sleep_night_of_november_29() -> Event {
        let mut payload = vec![0x0B, 1, 26, 11, 29, 85, 0x00, 0xF0, 0x00, 0x78, 0x00, 0x1E];
        payload.extend([0; 14]);
        payload.extend([2, 3, 23, 10, 2, 1, 30, 1, 6, 45, 3]);
        history(&payload)
    }

    fn spo2_of_november_29() -> Event {
        let mut percents = [0; 24];
        percents[0] = 98;
        percents[10] = 96;
        percents[11] = 97;
        percents[23] = 95;
        let mut payload = vec![0x11, 26, 11, 29];
        payload.extend(percents);
        history(&payload)
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        let written = Event::Written(C1215);
        vec![
            ("connected", connected()),
            ("subscribed 1214", Event::Subscribed(C1214)),
            ("subscribed 1216", Event::Subscribed(C1216)),
            ("mtu", Event::MtuChanged { mtu: 230 }),
            ("handshake written", written.clone()),
            ("phone state", reply(&PHONE_STATE_READY)),
            ("band info written", written.clone()),
            ("clock written", written.clone()),
            ("time again", reply(&TIME_AGAIN)),
            ("clock written again", written.clone()),
            ("time taken", reply(&TIME_TAKEN)),
            ("sleep token written", written.clone()),
            ("history request written", written.clone()),
            ("sleep token reply", notified(C1214, 0x30, &[0xAB; 33])),
            ("steps", steps_morning_of_november_28()),
            ("heart rate", heart_rate_afternoon_of_november_28()),
            ("sleep", sleep_night_of_november_29()),
            ("raw sleep", notified(C1216, 0x81, &[0; 10])),
            ("first probe written", written.clone()),
            ("first window", reply(&BATTERY_FULL)),
            ("spo2", spo2_of_november_29()),
            ("second probe written", written.clone()),
            ("second window", reply(&BATTERY_FULL)),
            ("last probe written", written),
            ("last window", reply(&BATTERY_FULL)),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = WiiteerSession::new(config(DeviceType::N02));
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

    /// The twelve morning hours of November 28, the first and last holding `[first, last]`.
    fn hours_of_november_28(
        [first, last]: [u32; 2],
        measurement: fn(u32) -> Measurement,
    ) -> Vec<Sample> {
        const MIDNIGHT: u32 = 1_795_804_200;
        const HOUR: u32 = 3_600;
        const LAST_HOUR: u32 = 11;
        (0..=LAST_HOUR)
            .map(|hour| match hour {
                0 => first,
                LAST_HOUR => last,
                _ => 0,
            })
            .zip((MIDNIGHT..).step_by(HOUR as usize))
            .map(|(value, start)| sample(start, start + HOUR, measurement(value)))
            .collect()
    }

    #[test]
    fn conversation_asks_for_all_history_once_the_watch_takes_the_clock() {
        assert_eq!(
            progress_after("time taken").map(|progress| progress.requests),
            Some(vec![
                pause(800),
                write(&SLEEP_TOKEN_REQUEST),
                pause(2_000),
                pause(800),
                write(&HISTORY_REQUEST_ALL),
                pause(3_000),
                pause(800),
                write(&BATTERY_REQUEST),
            ])
        );
    }

    #[test]
    fn conversation_opens_another_window_after_one_with_frames() {
        assert_eq!(
            progress_after("first window").map(|progress| progress.requests),
            Some(vec![pause(3_000), pause(800), write(&BATTERY_REQUEST)])
        );
    }

    #[test]
    fn conversation_gives_nothing_for_frames_without_samples() {
        let empty = ["sleep token reply", "raw sleep"];

        assert_eq!(
            empty.map(progress_after),
            empty.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_finishes_after_a_window_without_frames() {
        assert_eq!(
            progress_after("last window").map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn conversation_turns_the_history_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let heart_rate = |bpm| Measurement::HeartRate { bpm };
        let oxygen = |percent| Measurement::OxygenSaturation { percent };

        let expected = [
            hours_of_november_28([1_200, 300], Measurement::StepCount),
            hours_of_november_28([900, 250], |meters| Measurement::Distance { meters }),
            hours_of_november_28([188280, 37656], |joules| Measurement::ActiveEnergy {
                joules,
            }),
            vec![
                sample(1_795_847_400, 1_795_847_700, heart_rate(72)),
                sample(1_795_890_300, 1_795_890_600, heart_rate(80)),
                sample(
                    1_795_887_600,
                    1_795_896_000,
                    Measurement::Sleep(SleepStage::Light),
                ),
                sample(
                    1_795_896_000,
                    1_795_914_900,
                    Measurement::Sleep(SleepStage::Deep),
                ),
                sample(1_795_890_600, 1_795_894_200, oxygen(98)),
                sample(1_795_926_600, 1_795_930_200, oxygen(96)),
            ],
        ]
        .concat();

        assert_eq!(samples, Ok(expected));
    }
}
