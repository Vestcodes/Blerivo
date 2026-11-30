use super::commands::{SET_TIME, get_device_time_command, set_time_command};
use super::live::{
    REALTIME_DATA, decode_realtime_heart_rate, start_heart_rate_command, stop_realtime_command,
};
use super::sync::{HistorySync, Next, PhoneClock};
use crate::jstyle::{Error, is_reply_to};
use crate::readings::{Measurement, Sample};
use crate::session::{
    Characteristic, Clock, Event, LiveMeasurement, LiveSettings, Progress, Request, Session,
    SessionError, UnsupportedMeasurement, Uuid,
};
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

impl SessionConfig {
    fn phone_clock(&self) -> PhoneClock {
        PhoneClock {
            now: self.now,
            offset: self.offset,
        }
    }
}

/// One J-Style 1860 history sync: turn on FFF7, raise the MTU, read and set the clock, then pull the history.
/// A live session sets the clock the same way, then streams heart rate instead.
pub struct J1860Session {
    config: SessionConfig,
    purpose: Purpose,
    step: Step,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    LiveHeartRate(Clock),
}

enum Step {
    AwaitingServices,
    SettingClock(Link),
    Syncing(Link, HistorySync),
    Streaming(Link, Clock),
    /// Waits until the stop frame is written; the watch does not answer it.
    Closing,
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl J1860Session {
    pub fn new(config: SessionConfig) -> Self {
        J1860Session {
            config,
            purpose: Purpose::History,
            step: Step::AwaitingServices,
        }
    }

    /// Streams heart rate until stopped; the other measurements have no settled bytes.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        if live.measurement != LiveMeasurement::HeartRate {
            return Err(UnsupportedMeasurement(live.measurement));
        }
        Ok(J1860Session {
            purpose: Purpose::LiveHeartRate(live.clock),
            ..Self::new(config)
        })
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
            ) if is(characteristic, REPLIES) => self.take_reply(step, &value),
            (Step::Closing, Event::Written(_)) => Ok((Step::Finished, finished())),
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
        Ok((Step::SettingClock(link), requesting(requests)))
    }

    /// The device-time reply and anything else no step waits for leave the step as it is.
    fn take_reply(&self, step: Step, reply: &[u8]) -> Advance {
        match step {
            Step::SettingClock(link) if is_reply_to(reply, SET_TIME) => self.after_clock(link),
            Step::Streaming(link, clock) if is_reply_to(reply, REALTIME_DATA) => {
                take_heart_rate(link, clock, reply)
            }
            Step::Syncing(link, history) => take_history(link, history, reply),
            step => unchanged(step),
        }
    }

    fn after_clock(&self, link: Link) -> Advance {
        match self.purpose {
            Purpose::History => self.start_history(link),
            Purpose::LiveHeartRate(clock) => Ok((
                Step::Streaming(link, clock),
                requesting(vec![link.send(start_heart_rate_command())]),
            )),
        }
    }

    fn start_history(&self, link: Link) -> Advance {
        let history = HistorySync::new(self.config.phone_clock());
        let request = link.send(history.first_request()?);
        Ok((Step::Syncing(link, history), requesting(vec![request])))
    }
}

impl Session for J1860Session {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }

    /// A heart rate measurement closes once the stop frame is written; the watch answers none.
    fn stop(&mut self) -> Result<Progress, SessionError> {
        let Step::Streaming(link, _) = std::mem::replace(&mut self.step, Step::Finished) else {
            return Ok(finished());
        };
        self.step = Step::Closing;
        Ok(requesting(vec![link.send(stop_realtime_command())]))
    }
}

fn take_heart_rate(link: Link, clock: Clock, reply: &[u8]) -> Advance {
    let bpm = decode_realtime_heart_rate(reply)?;
    let now = clock();
    let samples = (bpm != 0)
        .then_some(Sample {
            start: now,
            end: now,
            measurement: Measurement::HeartRate { bpm },
        })
        .into_iter()
        .collect();
    let progress = Progress {
        samples,
        ..Progress::default()
    };
    Ok((Step::Streaming(link, clock), progress))
}

fn take_history(link: Link, mut history: HistorySync, notification: &[u8]) -> Advance {
    let Some(reply) = history.take(notification)? else {
        return unchanged(Step::Syncing(link, history));
    };
    let (step, progress) = match reply.next {
        Next::Listen => (Step::Syncing(link, history), Progress::default()),
        Next::Send(frame) => (
            Step::Syncing(link, history),
            requesting(vec![link.send(frame)]),
        ),
        Next::Finish => (Step::Finished, finished()),
    };
    let progress = Progress {
        samples: reply.samples,
        ..progress
    };
    Ok((step, progress))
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
    use crate::readings::SleepStage;
    use crate::time::UnixSeconds;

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
    const STEPS_START: [u8; 16] = [
        0x52, 0x00, 0x00, 0x00, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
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

    const LIVE_NOW_SECONDS: u32 = 1_795_928_400;
    const START_REALTIME_WITH_HEART_RATE: [u8; 16] = [
        0x09, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x0B,
    ];
    const STOP_REALTIME: [u8; 16] = [
        0x09, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x09,
    ];
    const REALTIME_PUSH: [u8; 23] = [
        0x09, 0xE1, 0x10, 0x00, 0x00, 0x20, 0x03, 0x00, 0x00, 0x30, 0x02, 0x00, 0x00, 0x58, 0x02,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x48, 0x01,
    ];
    const REALTIME_PUSH_WITHOUT_HEART_RATE: [u8; 23] = [
        0x09, 0xE1, 0x10, 0x00, 0x00, 0x20, 0x03, 0x00, 0x00, 0x30, 0x02, 0x00, 0x00, 0x58, 0x02,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    ];

    fn live_clock() -> UnixSeconds {
        UnixSeconds(LIVE_NOW_SECONDS)
    }

    fn live_session(measurement: LiveMeasurement) -> Result<J1860Session, UnsupportedMeasurement> {
        let live = LiveSettings {
            measurement,
            clock: live_clock,
        };
        J1860Session::live(INDIA_EVENING, live)
    }

    /// Plays the connect and the watch taking the clock; hands back the session and what that asked for.
    fn live_after_clock() -> (J1860Session, Progress) {
        let mut session = live_session(LiveMeasurement::HeartRate).expect("heart rate streams");
        let _ = session.handle(connected());
        let progress = session
            .handle(reply(&SET_TIME_REPLY))
            .expect("the clock is taken");
        (session, progress)
    }

    fn streaming() -> J1860Session {
        live_after_clock().0
    }

    #[test]
    fn refuses_a_live_measurement_the_watch_cannot_stream() {
        assert_eq!(
            live_session(LiveMeasurement::Activity).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Activity))
        );
    }

    #[test]
    fn starts_the_realtime_pushes_with_the_heart_rate_flag_once_the_clock_is_taken() {
        assert_eq!(
            live_after_clock().1.requests,
            vec![write(&START_REALTIME_WITH_HEART_RATE)]
        );
    }

    #[test]
    fn streams_the_heart_rate_of_a_realtime_push() {
        assert_eq!(
            streaming()
                .handle(reply(&REALTIME_PUSH))
                .ok()
                .map(|progress| progress.samples),
            Some(vec![Sample {
                start: live_clock(),
                end: live_clock(),
                measurement: Measurement::HeartRate { bpm: 72 }
            }])
        );
    }

    #[test]
    fn skips_a_zero_heart_rate() {
        assert_eq!(
            streaming()
                .handle(reply(&REALTIME_PUSH_WITHOUT_HEART_RATE))
                .ok()
                .map(|progress| progress.samples),
            Some(Vec::new())
        );
    }

    #[test]
    fn keeps_streaming_after_a_push() {
        assert_eq!(
            streaming()
                .handle(reply(&REALTIME_PUSH))
                .ok()
                .map(|progress| progress.finished),
            Some(false)
        );
    }

    #[test]
    fn stops_the_realtime_pushes() {
        assert_eq!(
            streaming().stop().ok().map(|progress| progress.requests),
            Some(vec![write(&STOP_REALTIME)])
        );
    }

    #[test]
    fn stays_open_until_the_stop_is_written() {
        assert_eq!(
            streaming().stop().ok().map(|progress| progress.finished),
            Some(false)
        );
    }

    #[test]
    fn finishes_once_the_stop_is_written() {
        let mut session = streaming();
        let _ = session.stop();

        assert_eq!(
            session
                .handle(Event::Written(FFF6))
                .ok()
                .map(|progress| progress.finished),
            Some(true)
        );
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
    fn ignores_a_set_time_reply_on_another_characteristic() {
        let mut session = session_setting_clock();
        let elsewhere = Event::Notified {
            characteristic: FFF6,
            value: SET_TIME_REPLY.to_vec(),
        };

        assert_eq!(session.handle(elsewhere).ok(), Some(Progress::default()));
    }

    #[test]
    fn asks_for_steps_once_the_watch_takes_the_clock() {
        let mut session = session_setting_clock();

        assert_eq!(
            session
                .handle(reply(&SET_TIME_REPLY))
                .ok()
                .map(|progress| progress.requests),
            Some(vec![write(&STEPS_START)])
        );
    }

    const STEPS_AT_8: [u8; 25] = [
        0x52, 0x01, 0x00, 0x26, 0x11, 0x29, 0x08, 0x00, 0x00, 0x23, 0x01, 0xD2, 0x04, 0xC8, 0x00,
        0x14, 0x19, 0x1E, 0x23, 0x28, 0x2D, 0x32, 0x2E, 0x00, 0x00,
    ];
    /// Movement 10, 50 and FF from 23:00 on the 28th.
    const SLEEP_AT_23: [u8; 34] = [
        0x53, 0x01, 0x00, 0x26, 0x11, 0x28, 0x23, 0x00, 0x00, 0x03, 0x0A, 0x32, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF, 0xFF, 0xFF,
    ];
    const HEART_RATE_AT_8_15_THEN_END: [u8; 12] = [
        0x55, 0x04, 0x00, 0x26, 0x11, 0x29, 0x08, 0x15, 0x30, 0x48, 0x55, 0xFF,
    ];
    const SPO2_AT_8_20_THEN_END: [u8; 12] = [
        0x60, 0x05, 0x00, 0x26, 0x11, 0x29, 0x08, 0x20, 0x45, 0x61, 0x60, 0xFF,
    ];
    /// HRV 45 and stress 25 at 09:00:10, then HRV 52 and no stress at 09:30:00.
    const VITALS_AT_9_THEN_END: [u8; 32] = [
        0x56, 0x06, 0x00, 0x26, 0x11, 0x29, 0x09, 0x00, 0x10, 0x2D, 0x1E, 0x46, 0x19, 0x78, 0x50,
        0x56, 0x07, 0x00, 0x26, 0x11, 0x29, 0x09, 0x30, 0x00, 0x34, 0x1E, 0x46, 0x00, 0x78, 0x50,
        0x56, 0xFF,
    ];
    const STEPS_STARTED_AT: u32 = 1_795_919_400;
    const SECONDS_PER_MINUTE: u32 = 60;
    const TEN_MINUTES: u32 = 10 * SECONDS_PER_MINUTE;

    fn conversation_events() -> Vec<(&'static str, Event)> {
        vec![
            ("connected", connected()),
            ("subscribed", Event::Subscribed(FFF7)),
            ("mtu", Event::MtuChanged { mtu: 512 }),
            ("device time asked", Event::Written(FFF6)),
            ("device time", reply(&DEVICE_TIME_REPLY)),
            ("clock written", Event::Written(FFF6)),
            ("clock taken", reply(&SET_TIME_REPLY)),
            ("steps asked", Event::Written(FFF6)),
            ("steps", reply(&STEPS_AT_8)),
            ("steps end", reply(&[0x52, 0xFF])),
            ("sleep asked", Event::Written(FFF6)),
            ("sleep", reply(&SLEEP_AT_23)),
            ("sleep end", reply(&[0x53, 0xFF])),
            ("heart rates asked", Event::Written(FFF6)),
            ("stray battery reply", reply(&[0x13, 0x55])),
            ("heart rates", reply(&HEART_RATE_AT_8_15_THEN_END)),
            ("spo2 asked", Event::Written(FFF6)),
            ("spo2", reply(&SPO2_AT_8_20_THEN_END)),
            ("vitals asked", Event::Written(FFF6)),
            ("vitals", reply(&VITALS_AT_9_THEN_END)),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = J1860Session::new(INDIA_EVENING);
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

    fn minute_steps(minute: u32, steps: u32) -> Sample {
        let start = STEPS_STARTED_AT + minute * SECONDS_PER_MINUTE;
        sample(
            start,
            start + SECONDS_PER_MINUTE,
            Measurement::StepCount(steps),
        )
    }

    #[test]
    fn conversation_asks_for_sleep_once_steps_end() {
        assert_eq!(
            progress_after("steps end").map(|progress| progress.requests),
            Some(vec![write(&[
                0x53, 0x00, 0x00, 0x00, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x01
            ])])
        );
    }

    #[test]
    fn conversation_asks_for_spot_heart_rates_once_sleep_ends() {
        assert_eq!(
            progress_after("sleep end").map(|progress| progress.requests),
            Some(vec![write(&[
                0x55, 0x00, 0x00, 0x00, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x03
            ])])
        );
    }

    #[test]
    fn conversation_asks_for_spo2_by_date_after_the_heart_rates() {
        assert_eq!(
            progress_after("heart rates").map(|progress| progress.requests),
            Some(vec![write(&[
                0x60, 0x00, 0x00, 0x00, 0x26, 0x11, 0x29, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0xC0
            ])])
        );
    }

    #[test]
    fn conversation_asks_for_the_vitals_once_spo2_ends() {
        assert_eq!(
            progress_after("spo2").map(|progress| progress.requests),
            Some(vec![write(&[
                0x56, 0x00, 0x00, 0x00, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x04
            ])])
        );
    }

    #[test]
    fn conversation_finishes_once_the_vitals_end() {
        assert_eq!(
            progress_after("vitals").map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn conversation_ignores_what_no_step_waits_for() {
        let ignored = [
            "subscribed",
            "mtu",
            "device time asked",
            "device time",
            "clock written",
            "stray battery reply",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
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
        let sleep = Measurement::Sleep;

        assert_eq!(
            samples,
            Ok(vec![
                minute_steps(0, 20),
                minute_steps(1, 25),
                minute_steps(2, 30),
                minute_steps(3, 35),
                minute_steps(4, 40),
                minute_steps(5, 45),
                minute_steps(6, 50),
                minute_steps(7, 46),
                minute_steps(8, 0),
                minute_steps(9, 0),
                sample(
                    STEPS_STARTED_AT,
                    STEPS_STARTED_AT + TEN_MINUTES,
                    Measurement::Distance { meters: 2_000 }
                ),
                sample(
                    STEPS_STARTED_AT,
                    STEPS_STARTED_AT + TEN_MINUTES,
                    Measurement::ActiveEnergy { joules: 51631 }
                ),
                sample(1_795_887_000, 1_795_887_300, sleep(SleepStage::Deep)),
                sample(1_795_887_300, 1_795_887_600, sleep(SleepStage::Rem)),
                sample(1_795_887_600, 1_795_887_900, sleep(SleepStage::Awake)),
                sample(
                    1_795_920_330,
                    1_795_920_330,
                    Measurement::HeartRate { bpm: 72 }
                ),
                sample(
                    1_795_920_645,
                    1_795_920_645,
                    Measurement::OxygenSaturation { percent: 97 }
                ),
                sample(
                    1_795_923_010,
                    1_795_923_010,
                    Measurement::HeartRateVariability { milliseconds: 45 }
                ),
                sample(
                    1_795_923_010,
                    1_795_923_010,
                    Measurement::Stress { score: 25 }
                ),
                sample(
                    1_795_923_010,
                    1_795_923_010,
                    Measurement::BloodPressure {
                        systolic_mmhg: 120,
                        diastolic_mmhg: 80
                    }
                ),
                sample(
                    1_795_924_800,
                    1_795_924_800,
                    Measurement::HeartRateVariability { milliseconds: 52 }
                ),
                sample(
                    1_795_924_800,
                    1_795_924_800,
                    Measurement::BloodPressure {
                        systolic_mmhg: 120,
                        diastolic_mmhg: 80
                    }
                ),
            ])
        );
    }
}
