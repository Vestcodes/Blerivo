use super::link::{Link, is_reply, subscriptions};
use super::live::{LiveStream, check_supported};
use super::resting_heart_rate::resting_heart_rate_push;
use super::sync::HistorySync;
use super::{Channel, FeatureBits, StepFormat, is_time_set, set_time_command};
use crate::readings::Sample;
use crate::session::{
    Characteristic, Event, LiveSettings, Progress, Request, Session, SessionError,
    UnsupportedMeasurement,
};
use crate::time::{LocalDate, LocalDateTime, UtcOffset};

/// The vendor SDK asks for it; every health command fits the default MTU anyway.
const REQUESTED_MTU: u16 = 247;

/// What the phone knows before it connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time; the watch takes it without a time zone.
    pub now: LocalDateTime,
    /// The offset in force now; every history time is local wall-clock time.
    pub offset: UtcOffset,
    /// The first local day to fetch; watches without dated history requests send all they keep.
    pub since: LocalDate,
}

/// One YC/UTE history sync: read the feature lists, set the clock, then pull steps, sleep, heart rate and SpO2.
/// A live session sets the clock the same way, then takes the watch's own pushes of one measurement.
pub struct YcUteSession {
    config: SessionConfig,
    purpose: Purpose,
    step: Step,
}

#[derive(Clone, Copy)]
enum Purpose {
    History,
    Live(LiveSettings),
}

enum Step {
    AwaitingServices,
    ReadingCommandLists(Link),
    ReadingDataLists { link: Link, command_read: Vec<u8> },
    SettingClock(Link, HistorySync),
    Syncing(Link, HistorySync),
    SettingLiveClock(LiveStream),
    Streaming(LiveStream),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl YcUteSession {
    pub fn new(config: SessionConfig) -> Self {
        YcUteSession {
            config,
            purpose: Purpose::History,
            step: Step::AwaitingServices,
        }
    }

    /// Takes the heart rate or current-hour step pushes the watch sends unasked; the facts name no request that
    /// starts them, so none is sent.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let purpose = Purpose::Live(check_supported(live)?);
        Ok(YcUteSession {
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
            (
                Step::ReadingCommandLists(link),
                Event::Read {
                    characteristic,
                    value,
                },
            ) if characteristic == link.characteristic(Channel::Main) => {
                let step = Step::ReadingDataLists {
                    link,
                    command_read: value,
                };
                Ok((step, Progress::default()))
            }
            (
                Step::ReadingDataLists { link, command_read },
                Event::Read {
                    characteristic,
                    value,
                },
            ) if characteristic == link.characteristic(Channel::Bulk) => {
                self.set_clock(link, &FeatureBits::from_reads(&command_read, &value))
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if is_reply(characteristic) => take_frame(step, &value, self.config.offset),
            (step, _) => unchanged(step),
        }
    }

    fn set_clock(&self, link: Link, features: &FeatureBits) -> Advance {
        let request = link.send(&set_time_command(self.config.now));
        let step = match self.purpose {
            Purpose::History => Step::SettingClock(
                link,
                HistorySync::new(features, self.config.since, self.config.offset),
            ),
            Purpose::Live(live) => Step::SettingLiveClock(LiveStream::new(
                live,
                self.config.offset,
                StepFormat::from(features),
            )),
        };
        Ok((step, requesting(vec![request])))
    }
}

impl Session for YcUteSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// The vendor SDK subscribes, reads feature lists 1-7, asks for the MTU, then reads lists 8-13.
fn connect(characteristics: &[Characteristic]) -> Advance {
    let link = Link::find(characteristics)?;
    let mut requests = subscriptions(characteristics);
    requests.extend([
        link.read(Channel::Main),
        Request::RequestMtu { mtu: REQUESTED_MTU },
        link.read(Channel::Bulk),
    ]);
    Ok((Step::ReadingCommandLists(link), requesting(requests)))
}

fn take_frame(step: Step, frame: &[u8], offset: UtcOffset) -> Advance {
    match step {
        Step::Streaming(stream) => {
            let progress = Progress {
                samples: stream.take(frame),
                ..Progress::default()
            };
            Ok((Step::Streaming(stream), progress))
        }
        Step::SettingLiveClock(stream) if is_time_set(frame) => {
            Ok((Step::Streaming(stream), Progress::default()))
        }
        step @ Step::SettingLiveClock(_) => unchanged(step),
        step => take_history_frame(step, frame, offset),
    }
}

fn take_history_frame(step: Step, frame: &[u8], offset: UtcOffset) -> Advance {
    if let Some(resting) = resting_heart_rate_push(frame, offset) {
        let progress = Progress {
            samples: vec![resting],
            ..Progress::default()
        };
        return Ok((step, progress));
    }
    match step {
        Step::SettingClock(link, history) if is_time_set(frame) => {
            ask_next(link, history, Vec::new())
        }
        Step::Syncing(link, history) => take_history_reply(link, history, frame),
        step => unchanged(step),
    }
}

fn take_history_reply(link: Link, mut history: HistorySync, frame: &[u8]) -> Advance {
    let Some(samples) = history.take(frame)? else {
        return unchanged(Step::Syncing(link, history));
    };
    ask_next(link, history, samples)
}

/// Hands over a reply's samples with the next request, or finishes once every request is answered.
fn ask_next(link: Link, history: HistorySync, samples: Vec<Sample>) -> Advance {
    match history.current_request().map(|command| link.send(command)) {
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
    use crate::session::{LiveMeasurement, Uuid};
    use crate::time::UnixSeconds;

    const SERVICE_A: Uuid = Uuid::short(0x55FF);
    const SERVICE_B: Uuid = Uuid::short(0x56FF);
    const MAIN_WRITE: Characteristic = on(SERVICE_A, Uuid::short(0x33F1));
    const MAIN_NOTIFY: Characteristic = on(SERVICE_A, Uuid::short(0x33F2));
    const BULK_WRITE: Characteristic = on(SERVICE_B, Uuid::short(0x34F1));
    const BULK_NOTIFY: Characteristic = on(SERVICE_B, Uuid::short(0x34F2));
    const UTE_NOTIFY: Characteristic =
        on(SERVICE_A, Uuid(0x5F78_DF94_798C_46F5_990A_B3EB_6A06_5C88));
    const JIELI_NOTIFY: Characteristic = on(Uuid::short(0xAE00), Uuid::short(0xAE02));
    /// Lists 1 (heart rate), 2 (f7 heart rate), 4 (dated history, 31 sleep), 5 (SpO2) and 6 (stress).
    const COMMAND_LISTS: [u8; 20] = [
        0x00, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x40, 0x04, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x40, 0x00, 0x08, 0x00, 0x00,
    ];
    /// A 244-byte write length and list 8 (five-minute blocks).
    const DATA_LISTS: [u8; 20] = [
        0x00, 0xF4, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x02, 0x00,
    ];
    const CONFIG: SessionConfig = SessionConfig {
        now: LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 10,
            minute: 0,
            second: 0,
        },
        offset: UtcOffset { minutes: 330 },
        since: LocalDate {
            year: 2026,
            month: 11,
            day: 28,
        },
    };

    const fn on(service: Uuid, uuid: Uuid) -> Characteristic {
        Characteristic { service, uuid }
    }

    fn notified(characteristic: Characteristic, value: &[u8]) -> Event {
        Event::Notified {
            characteristic,
            value: value.to_vec(),
        }
    }

    fn read(characteristic: Characteristic, value: &[u8]) -> Event {
        Event::Read {
            characteristic,
            value: value.to_vec(),
        }
    }

    const LIVE_NOW_SECONDS: u32 = 1_795_928_400;
    const HEART_RATE_PUSH: [u8; 9] = [0xF7, 0x03, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x1E, 0x48];

    fn live_clock() -> UnixSeconds {
        UnixSeconds(LIVE_NOW_SECONDS)
    }

    fn live_session(measurement: LiveMeasurement) -> Result<YcUteSession, UnsupportedMeasurement> {
        let live = LiveSettings {
            measurement,
            clock: live_clock,
        };
        YcUteSession::live(CONFIG, live)
    }

    /// Plays the connect and the two feature reads of a heart rate session; the watch has not taken the clock.
    fn session_awaiting_clock_ack() -> YcUteSession {
        let mut session = live_session(LiveMeasurement::HeartRate).expect("heart rate streams");
        let events = [
            Event::Connected {
                characteristics: vec![MAIN_WRITE, MAIN_NOTIFY, BULK_WRITE, BULK_NOTIFY],
            },
            read(MAIN_WRITE, &COMMAND_LISTS),
            read(BULK_WRITE, &DATA_LISTS),
        ];
        for event in events {
            session.handle(event).expect("the handshake goes through");
        }
        session
    }

    fn streaming_session() -> YcUteSession {
        let mut session = session_awaiting_clock_ack();
        session
            .handle(notified(MAIN_NOTIFY, &[0xA3]))
            .expect("the clock is taken");
        session
    }

    #[test]
    fn refuses_a_live_measurement_the_watch_cannot_push() {
        assert_eq!(
            live_session(LiveMeasurement::Stress).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }

    #[test]
    fn asks_for_nothing_once_the_clock_is_taken() {
        let mut session = session_awaiting_clock_ack();

        assert_eq!(
            session.handle(notified(MAIN_NOTIFY, &[0xA3])).ok(),
            Some(Progress::default())
        );
    }

    #[test]
    fn streams_a_heart_rate_the_watch_pushes() {
        assert_eq!(
            streaming_session()
                .handle(notified(MAIN_NOTIFY, &HEART_RATE_PUSH))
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
    fn keeps_streaming_after_a_push() {
        assert_eq!(
            streaming_session()
                .handle(notified(MAIN_NOTIFY, &HEART_RATE_PUSH))
                .ok()
                .map(|progress| progress.finished),
            Some(false)
        );
    }

    #[test]
    fn takes_no_push_before_the_clock_is_taken() {
        let mut session = session_awaiting_clock_ack();

        let _ = session.handle(notified(MAIN_NOTIFY, &HEART_RATE_PUSH));

        assert_eq!(
            session.handle(notified(MAIN_NOTIFY, &HEART_RATE_PUSH)).ok(),
            Some(Progress::default())
        );
    }

    #[test]
    fn takes_no_resting_heart_rate_push_while_streaming() {
        let resting = [0xF7, 0x05, 0x07, 0xEA, 0x0B, 0x1D, 0x07, 0x1E, 0x3A];

        assert_eq!(
            streaming_session()
                .handle(notified(MAIN_NOTIFY, &resting))
                .ok()
                .map(|progress| progress.samples),
            Some(Vec::new())
        );
    }

    #[test]
    fn takes_no_resting_heart_rate_push_before_the_clock_is_taken() {
        let resting = [0xF7, 0x05, 0x07, 0xEA, 0x0B, 0x1D, 0x07, 0x1E, 0x3A];
        let mut session = session_awaiting_clock_ack();

        assert_eq!(
            session
                .handle(notified(MAIN_NOTIFY, &resting))
                .ok()
                .map(|progress| progress.samples),
            Some(Vec::new())
        );
    }

    #[test]
    fn waits_for_the_second_feature_read_before_setting_the_clock() {
        let mut session = YcUteSession::new(CONFIG);
        let _ = session.handle(Event::Connected {
            characteristics: vec![MAIN_WRITE, MAIN_NOTIFY, BULK_WRITE, BULK_NOTIFY],
        });

        assert_eq!(
            session.handle(read(MAIN_WRITE, &COMMAND_LISTS)).ok(),
            Some(Progress::default())
        );
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        let reply = |label, value: &[u8]| (label, notified(MAIN_NOTIFY, value));
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![
                        JIELI_NOTIFY,
                        BULK_NOTIFY,
                        MAIN_WRITE,
                        UTE_NOTIFY,
                        BULK_WRITE,
                        MAIN_NOTIFY,
                    ],
                },
            ),
            ("subscribed", Event::Subscribed(MAIN_NOTIFY)),
            ("subscribed", Event::Subscribed(BULK_NOTIFY)),
            ("subscribed", Event::Subscribed(UTE_NOTIFY)),
            ("subscribed", Event::Subscribed(JIELI_NOTIFY)),
            ("command lists", read(MAIN_WRITE, &COMMAND_LISTS)),
            ("mtu", Event::MtuChanged { mtu: 247 }),
            ("data lists", read(BULK_WRITE, &DATA_LISTS)),
            ("written", Event::Written(MAIN_WRITE)),
            (
                "live steps",
                notified(
                    MAIN_NOTIFY,
                    &[0xB1, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x00, 0x0A],
                ),
            ),
            reply("time set", &[0xA3]),
            ("written", Event::Written(MAIN_WRITE)),
            reply(
                "steps 28th",
                &[0xB2, 0x07, 0xEA, 0x0B, 0x1C, 0x08, 0x04, 0xD2],
            ),
            ("other channel", notified(JIELI_NOTIFY, &[0xB2, 0xFD])),
            reply(
                "steps 29th",
                &[0xB2, 0x07, 0xEA, 0x0B, 0x1D, 0x09, 0x00, 0x64],
            ),
            reply("steps end", &[0xB2, 0xFD]),
            ("written", Event::Written(MAIN_WRITE)),
            reply(
                "night of the 29th",
                &[0x31, 0x01, 0x07, 0xEA, 0x0B, 0x1D, 0x01],
            ),
            (
                "sleep segments",
                notified(
                    BULK_NOTIFY,
                    &[
                        0x32, 0x17, 0x00, 0x02, 0x00, 0x00, 0x32, 0x00, 0x00, 0x01, 0x00, 0x00,
                        0x5A,
                    ],
                ),
            ),
            reply("sleep end", &[0x31, 0x02]),
            ("written", Event::Written(MAIN_WRITE)),
            reply(
                "heart rate block",
                &[
                    0xF7, 0x07, 0xEA, 0x0B, 0x1D, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0xC8, 0x48, 0x4A,
                ],
            ),
            reply(
                "live heart rate",
                &[0xF7, 0x03, 0x07, 0xEA, 0x0B, 0x1D, 0x01, 0x05, 0x48],
            ),
            reply(
                "resting heart rate",
                &[0xF7, 0x05, 0x07, 0xEA, 0x0B, 0x1D, 0x07, 0x1E, 0x3A],
            ),
            reply("heart rate end", &[0xF7, 0xFD]),
            ("written", Event::Written(MAIN_WRITE)),
            reply(
                "spo2 block",
                &[
                    0x34, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x02, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
                    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x61, 0x62,
                ],
            ),
            reply("spo2 end", &[0x34, 0xFA, 0xFD, 0xFA]),
            reply(
                "stress block",
                &[
                    0x44, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x03, 0x00, 0x0A, 0x2D, 0x1E, 0xFF, 0xFF,
                    0xFF, 0x0B, 0x65, 0x1F, 0x0C, 0x00, 0x20, 0x0D, 0x3C, 0x21,
                ],
            ),
            reply("stress end", &[0x44, 0xFA, 0xFD, 0x73]),
            reply("late frame", &[0xB2, 0xFD]),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = YcUteSession::new(CONFIG);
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
    fn conversation_subscribes_then_reads_the_feature_lists_around_the_mtu_request() {
        assert_eq!(
            progress_after("connected").map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(MAIN_NOTIFY),
                Request::Subscribe(BULK_NOTIFY),
                Request::Subscribe(UTE_NOTIFY),
                Request::Subscribe(JIELI_NOTIFY),
                Request::Read(MAIN_WRITE),
                Request::RequestMtu { mtu: 247 },
                Request::Read(BULK_WRITE),
            ])
        );
    }

    #[test]
    fn conversation_writes_the_clock_then_steps_sleep_heart_rate_spo2_and_stress_requests() {
        let writes = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.requests)
                .filter(|request| matches!(request, Request::Write { .. }))
                .collect::<Vec<_>>()
        });
        let write = |value: &[u8]| Request::Write {
            characteristic: MAIN_WRITE,
            value: value.to_vec(),
            with_response: true,
        };

        assert_eq!(
            writes,
            Ok(vec![
                write(&[0xA3, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x00, 0x00]),
                write(&[0xB2, 0xFA, 0x07, 0xEA, 0x0B, 0x1C, 0x00, 0x00]),
                write(&[0x31, 0x01]),
                write(&[0xF7, 0xFA, 0x07, 0xEA, 0x0B, 0x1C, 0x00, 0x00]),
                write(&[0x34, 0xFA, 0x07, 0xEA, 0x0B, 0x1C, 0x00, 0x00]),
                write(&[0x44, 0xFA, 0x07, 0xEA, 0x0B, 0x1C, 0x00, 0x00]),
            ])
        );
    }

    #[test]
    fn conversation_ignores_pushes_and_frames_on_other_characteristics() {
        let ignored = ["live steps", "other channel", "live heart rate"];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_keeps_waiting_for_the_heart_rate_end_after_a_resting_push() {
        assert_eq!(
            progress_after("heart rate end").map(|progress| progress.requests.len()),
            Some(1)
        );
    }

    #[test]
    fn conversation_finishes_after_the_stress_reply() {
        assert_eq!(
            progress_after("stress end").map(|progress| (progress.requests, progress.finished)),
            Some((Vec::new(), true))
        );
    }

    #[test]
    fn conversation_stays_finished_after_the_last_reply() {
        assert_eq!(
            progress_after("late frame").map(|progress| progress.finished),
            Some(true)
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
        let sleep = Measurement::Sleep;

        assert_eq!(
            samples,
            Ok(vec![
                sample(1_795_833_000, 1_795_836_600, Measurement::StepCount(1_234)),
                sample(1_795_923_000, 1_795_926_600, Measurement::StepCount(100)),
                sample(1_795_887_000, 1_795_890_000, sleep(SleepStage::Light)),
                sample(1_795_890_000, 1_795_895_400, sleep(SleepStage::Deep)),
                sample(
                    1_795_917_600,
                    1_795_917_600,
                    Measurement::RestingHeartRate { bpm: 58 }
                ),
                sample(1_795_893_900, 1_795_894_200, heart_rate(72)),
                sample(1_795_894_200, 1_795_894_500, heart_rate(74)),
                sample(1_795_897_500, 1_795_897_800, spo2(97)),
                sample(1_795_897_800, 1_795_898_100, spo2(98)),
                sample(1_795_894_800, 1_795_895_400, stress(45)),
                sample(1_795_897_200, 1_795_897_800, stress(60)),
            ])
        );
    }

    /// List 8 with the eb step and ec sleep layouts, which let the watch measure distance and energy.
    const EB_DATA_LISTS: [u8; 20] = [
        0x00, 0xF4, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x20,
    ];

    /// A watch with no feature but the eb layouts, so only steps and sleep are asked for.
    fn eb_conversation_events() -> Vec<(&'static str, Event)> {
        let mut events: Vec<_> = conversation_events()
            .into_iter()
            .take_while(|(label, _)| *label != "command lists")
            .collect();
        events.extend([
            ("command lists", read(MAIN_WRITE, &[0; 20])),
            ("mtu", Event::MtuChanged { mtu: 247 }),
            ("data lists", read(BULK_WRITE, &EB_DATA_LISTS)),
            ("time set", notified(MAIN_NOTIFY, &[0xA3])),
            (
                "eb hour of the 28th",
                notified(
                    BULK_NOTIFY,
                    &[
                        0xEB, 0x02, 0x07, 0xEA, 0x0B, 0x1C, 0x08, 0x04, 0xD2, 0x03, 0xE8, 0x01,
                        0x86, 0xA0,
                    ],
                ),
            ),
            (
                "eb hour of the 29th",
                notified(
                    BULK_NOTIFY,
                    &[
                        0xEB, 0x02, 0x07, 0xEA, 0x0B, 0x1D, 0x09, 0x00, 0x64, 0x00, 0x50, 0x00,
                        0x05, 0xDC,
                    ],
                ),
            ),
            ("eb steps end", notified(BULK_NOTIFY, &[0xEB, 0x02, 0xFD])),
            ("ec sleep end", notified(MAIN_NOTIFY, &[0xEC, 0x03])),
        ]);
        events
    }

    #[test]
    fn eb_conversation_turns_each_hour_into_steps_distance_and_energy() {
        let mut session = YcUteSession::new(CONFIG);
        let samples: Result<Vec<_>, String> = eb_conversation_events()
            .into_iter()
            .map(|(_, event)| {
                session
                    .handle(event)
                    .map(|progress| progress.samples)
                    .map_err(|error| error.to_string())
            })
            .collect();
        let hour = |start, steps, meters, joules| {
            [
                sample(start, start + 3_600, Measurement::StepCount(steps)),
                sample(start, start + 3_600, Measurement::Distance { meters }),
                sample(start, start + 3_600, Measurement::ActiveEnergy { joules }),
            ]
        };

        assert_eq!(
            samples.map(|replies| replies.concat()),
            Ok([
                hour(1_795_833_000, 1_234, 1_000, 418400),
                hour(1_795_923_000, 100, 80, 6276)
            ]
            .concat())
        );
    }

    #[test]
    fn eb_conversation_finishes_after_the_ec_sleep_reply() {
        let mut session = YcUteSession::new(CONFIG);
        let last = eb_conversation_events()
            .into_iter()
            .map(|(_, event)| session.handle(event).ok())
            .last();

        assert_eq!(last.flatten().map(|progress| progress.finished), Some(true));
    }
}
