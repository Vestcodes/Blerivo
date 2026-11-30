use super::link::{Link, Outgoing, Replies, Reply, carries_replies, subscriptions};
use super::live::LiveStream;
use super::sync::{HealthSync, HistoryDays, StressSupport};
use super::{
    BindOutcome, DeviceInfo, Error, FeatureCode, FunctionTable, ShortFrame, bind_request,
    decode_bind_result, decode_device_info, device_info_request, extended_function_table_request,
    function_table_request, health_sync_end_request, realtime_data_request, set_time_request,
    set_v3_time_request,
};
use crate::session::{
    Characteristic, Event, LiveSettings, Progress, Request, Session, SessionError,
    UnsupportedMeasurement,
};
use crate::time::{LocalDateTime, UtcOffset};

const REQUESTED_MTU: u16 = 247;
/// Older firmware leaves the protocol version out of 02 01, so it counts as below every version threshold.
const UNREPORTED_PROTOCOL_VERSION: u16 = 0;

/// What the phone knows before it connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// The phone's local wall-clock time.
    pub now: LocalDateTime,
    /// The offset in force now; V3 watches take it with the clock (the vendor sends it without daylight saving).
    pub offset: UtcOffset,
    pub history_days: HistoryDays,
}

/// One TouchGui sync: exchange the MTU, read the device info and feature table, bind, set the clock, then pull the
/// health history and end the sync.
pub struct TouchGuiSession {
    config: SessionConfig,
    purpose: Purpose,
    replies: Replies,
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
    ReadingDeviceInfo(Link),
    ReadingFunctionTable(Link, DeviceInfo),
    ReadingExtendedTable(Link, DeviceInfo),
    Binding(Link, DeviceInfo, StressSupport),
    Syncing(Link, HealthSync),
    Polling(Link, LiveStream),
    Ending(Link),
    Finished,
}

type Advance = Result<(Step, Progress), SessionError>;

impl TouchGuiSession {
    pub fn new(config: SessionConfig) -> Self {
        TouchGuiSession {
            config,
            purpose: Purpose::History,
            replies: Replies::default(),
            step: Step::AwaitingServices,
        }
    }

    /// Polls the watch once for today's steps or its current heart rate, after the same handshake and clock.
    pub fn live(config: SessionConfig, live: LiveSettings) -> Result<Self, UnsupportedMeasurement> {
        let purpose = Purpose::Live(LiveStream::new(live, config.offset)?);
        Ok(TouchGuiSession {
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
            (Step::ExchangingMtu(link), Event::MtuChanged { mtu }) => {
                let link = link.after_mtu_exchange(mtu);
                sending(Step::ReadingDeviceInfo(link), link, device_info_request())
            }
            (Step::Ending(link), Event::Written(characteristic))
                if characteristic == link.health_sync() =>
            {
                Ok((Step::Finished, finished()))
            }
            (
                step,
                Event::Notified {
                    characteristic,
                    value,
                },
            ) if carries_replies(characteristic) => self.receive(step, &value),
            (step, _) => unchanged(step),
        }
    }

    fn receive(&mut self, step: Step, notification: &[u8]) -> Advance {
        match (step, self.replies.push(notification)) {
            (Step::Syncing(link, sync), Some(reply)) => take_sync_reply(link, sync, &reply),
            (Step::Polling(link, stream), Some(Reply::Short(frame))) => {
                take_live_reply(link, stream, &frame)
            }
            (step, Some(Reply::Short(frame))) => self.take_handshake_reply(step, &frame),
            (step, _) => unchanged(step),
        }
    }

    fn take_handshake_reply(&self, step: Step, frame: &ShortFrame) -> Advance {
        match step {
            Step::ReadingDeviceInfo(link) if frame.answers(&device_info_request()) => {
                read_function_table(link, decode_device_info(&frame.payload)?)
            }
            Step::ReadingFunctionTable(link, info)
                if frame.answers(&function_table_request(&info)) =>
            {
                read_extended_table_or_bind(link, info, FunctionTable::from(frame.clone()))
            }
            Step::ReadingExtendedTable(link, info)
                if frame.answers(&extended_function_table_request()) =>
            {
                let stress = StressSupport::of(&FunctionTable::from(frame.clone()));
                bind(link, info, stress)
            }
            Step::Binding(link, info, stress) if frame.answers(&bind_request()) => {
                let outcome = decode_bind_result(&frame.payload)?.outcome;
                self.bound(link, info, stress, outcome)
            }
            step => unchanged(step),
        }
    }

    /// NoiseFit reports any result but 0 as a failed connect and disconnects.
    fn bound(
        &self,
        link: Link,
        info: DeviceInfo,
        stress: StressSupport,
        outcome: BindOutcome,
    ) -> Advance {
        match outcome {
            BindOutcome::Accepted => self.set_clock_then_continue(link, info, stress),
            BindOutcome::Refused { code } => Err(Error::BindRefused { code }.into()),
        }
    }

    /// The clock takes no documented reply, so the health sync, or the live poll, starts right after it.
    fn set_clock_then_continue(
        &self,
        link: Link,
        info: DeviceInfo,
        stress: StressSupport,
    ) -> Advance {
        if let Purpose::Live(stream) = self.purpose {
            return self.set_clock_then_poll(link, &info, stream);
        }
        let sync = HealthSync::new(self.config.offset, self.config.history_days, stress);
        let mut requests = link.send(Outgoing::Short(self.set_time(&info)));
        requests.extend(
            sync.outgoing()
                .into_iter()
                .flat_map(|start| link.send(start)),
        );
        Ok((Step::Syncing(link, sync), requesting(requests)))
    }

    fn set_clock_then_poll(&self, link: Link, info: &DeviceInfo, stream: LiveStream) -> Advance {
        let mut requests = link.send(Outgoing::Short(self.set_time(info)));
        requests.extend(link.send(Outgoing::Short(realtime_data_request())));
        Ok((Step::Polling(link, stream), requesting(requests)))
    }

    fn set_time(&self, info: &DeviceInfo) -> Vec<u8> {
        if info.uses_v3_protocol() {
            let version = info.protocol_version.unwrap_or(UNREPORTED_PROTOCOL_VERSION);
            set_v3_time_request(self.config.now, self.config.offset, version)
        } else {
            set_time_request(self.config.now)
        }
    }
}

impl Session for TouchGuiSession {
    fn handle(&mut self, event: Event) -> Result<Progress, SessionError> {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        let (step, progress) = self.advance(step, event)?;
        self.step = step;
        Ok(progress)
    }
}

/// Notifications first, then the MTU; the link is ready once the MTU is known.
fn connect(characteristics: &[Characteristic]) -> Advance {
    let link = Link::for_watch(characteristics)?;
    let mut requests = subscriptions(characteristics);
    requests.push(Request::RequestMtu { mtu: REQUESTED_MTU });
    Ok((Step::ExchangingMtu(link), requesting(requests)))
}

fn take_live_reply(link: Link, stream: LiveStream, frame: &ShortFrame) -> Advance {
    let Some(samples) = stream.take(frame)? else {
        return unchanged(Step::Polling(link, stream));
    };
    let progress = Progress {
        samples,
        ..finished()
    };
    Ok((Step::Finished, progress))
}

fn take_sync_reply(link: Link, mut sync: HealthSync, reply: &Reply) -> Advance {
    let Some(samples) = sync.take(reply)? else {
        return unchanged(Step::Syncing(link, sync));
    };
    let (step, requests) = match sync.outgoing() {
        Some(next) => (Step::Syncing(link, sync), link.send(next)),
        None => (Step::Ending(link), end_sync(link)),
    };
    let progress = Progress {
        samples,
        ..requesting(requests)
    };
    Ok((step, progress))
}

/// 08 02 takes no documented reply; the session finishes once it is written.
fn end_sync(link: Link) -> Vec<Request> {
    link.send(Outgoing::Short(health_sync_end_request()))
}

fn read_function_table(link: Link, info: DeviceInfo) -> Advance {
    let request = function_table_request(&info);
    sending(Step::ReadingFunctionTable(link, info), link, request)
}

fn read_extended_table_or_bind(link: Link, info: DeviceInfo, table: FunctionTable) -> Advance {
    if table.supports(FeatureCode::EXTENDED_TABLE) {
        let request = extended_function_table_request();
        sending(Step::ReadingExtendedTable(link, info), link, request)
    } else {
        bind(link, info, StressSupport::of(&table))
    }
}

/// NoiseFit stops in DFU mode instead of binding a watch that must update its firmware.
fn bind(link: Link, info: DeviceInfo, stress: StressSupport) -> Advance {
    if info.needs_forced_update() {
        return Err(Error::FirmwareUpdateRequired.into());
    }
    sending(Step::Binding(link, info, stress), link, bind_request())
}

fn sending(step: Step, link: Link, frame: Vec<u8>) -> Advance {
    Ok((step, requesting(link.send(Outgoing::Short(frame)))))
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
    use crate::session::{LiveMeasurement, Uuid};
    use crate::time::UnixSeconds;

    const MAIN_SERVICE: Uuid = Uuid::short(0x27F0);
    const SYNC_WRITE: Characteristic = on(MAIN_SERVICE, 0x27F6);
    const COMMANDS_WRITE: Characteristic = on(MAIN_SERVICE, 0x27F1);
    const NOTIFY: Characteristic = on(MAIN_SERVICE, 0x27F2);
    const LOG_STREAM: Characteristic = on(Uuid::short(0x2760), 0x2762);
    const NOVEMBER_29_2026_10_AM: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 0,
        second: 0,
    };
    const CONFIG: SessionConfig = SessionConfig {
        now: NOVEMBER_29_2026_10_AM,
        offset: UtcOffset { minutes: 330 },
        history_days: HistoryDays::new(1),
    };
    const V3_DEVICE_INFO: [u8; 17] = [
        0x02, 0x01, 0x00, 0x02, 0x05, 0x00, 0x00, 0x50, 0x01, 0x00, 0x01, 0x00, 0x02, 0x00, 0x13,
        0x03, 0x00,
    ];
    const OLDER_DEVICE_INFO: [u8; 17] = [
        0x02, 0x01, 0x00, 0x02, 0x05, 0x00, 0x00, 0x50, 0x01, 0x00, 0x01, 0x00, 0x02, 0x00, 0x05,
        0x01, 0x00,
    ];
    const FUNCTION_TABLE_V2: [u8; 10] =
        [0x02, 0x09, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00];
    const BIND: [u8; 6] = [0x04, 0x01, 0xF3, 0x00, 0x00, 0x00];
    const BIND_ACCEPTED: [u8; 4] = [0x04, 0x01, 0x00, 0x00];
    const SET_V3_TIME: [u8; 16] = [
        0x03, 0x01, 0xEA, 0x07, 0x0B, 0x1D, 0x0A, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x4A,
        0x01,
    ];

    const fn on(service: Uuid, uuid: u16) -> Characteristic {
        Characteristic {
            service,
            uuid: Uuid::short(uuid),
        }
    }

    fn notified(value: &[u8]) -> Event {
        Event::Notified {
            characteristic: NOTIFY,
            value: value.to_vec(),
        }
    }

    fn write(characteristic: Characteristic, value: &[u8]) -> Request {
        Request::Write {
            characteristic,
            value: value.to_vec(),
            with_response: false,
        }
    }

    fn command(value: &[u8]) -> Request {
        write(COMMANDS_WRITE, value)
    }

    fn session_reading_device_info() -> TouchGuiSession {
        let mut session = TouchGuiSession::new(CONFIG);
        let _ = session.handle(Event::Connected {
            characteristics: vec![SYNC_WRITE, COMMANDS_WRITE, NOTIFY],
        });
        let _ = session.handle(Event::MtuChanged { mtu: 247 });
        session
    }

    fn requests_after(session: &mut TouchGuiSession, event: Event) -> Option<Vec<Request>> {
        session.handle(event).ok().map(|progress| progress.requests)
    }

    fn error_after(session: &mut TouchGuiSession, event: Event) -> Option<Error> {
        session
            .handle(event)
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    fn session_binding(device_info: &[u8]) -> TouchGuiSession {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(device_info));
        let _ = session.handle(notified(&FUNCTION_TABLE_V2));
        session
    }

    const LIVE_NOW_SECONDS: u32 = 1_795_928_400;
    const LOCAL_MIDNIGHT_SECONDS: u32 = 1_795_890_600;
    const REALTIME_DATA_REQUEST: [u8; 2] = [0x02, 0xA0];
    const REALTIME_DATA_REPLY: [u8; 19] = [
        0x02, 0xA0, 0xE1, 0x10, 0x00, 0x00, 0x20, 0x03, 0x00, 0x00, 0x30, 0x02, 0x00, 0x00, 0x58,
        0x02, 0x00, 0x00, 0x48,
    ];
    const REALTIME_DATA_REPLY_WITHOUT_HEART_RATE: [u8; 19] = [
        0x02, 0xA0, 0xE1, 0x10, 0x00, 0x00, 0x20, 0x03, 0x00, 0x00, 0x30, 0x02, 0x00, 0x00, 0x58,
        0x02, 0x00, 0x00, 0x00,
    ];

    fn live_clock() -> UnixSeconds {
        UnixSeconds(LIVE_NOW_SECONDS)
    }

    fn live_session(
        measurement: LiveMeasurement,
    ) -> Result<TouchGuiSession, UnsupportedMeasurement> {
        let live = LiveSettings {
            measurement,
            clock: live_clock,
        };
        TouchGuiSession::live(CONFIG, live)
    }

    /// Plays the handshake up to the watch accepting the bind; hands back the session and what that asked for.
    fn bound_live_session(measurement: LiveMeasurement) -> (TouchGuiSession, Progress) {
        let mut session = live_session(measurement).expect("a supported measurement");
        let connected = Event::Connected {
            characteristics: vec![SYNC_WRITE, COMMANDS_WRITE, NOTIFY],
        };
        let mut progress = session.handle(connected).expect("the watch is connected");
        for event in [
            Event::MtuChanged { mtu: 247 },
            notified(&V3_DEVICE_INFO),
            notified(&FUNCTION_TABLE_V2),
            notified(&BIND_ACCEPTED),
        ] {
            progress = session.handle(event).expect("the handshake goes through");
        }
        (session, progress)
    }

    fn live_progress_after_poll(measurement: LiveMeasurement, poll_reply: &[u8]) -> Progress {
        let (mut session, _) = bound_live_session(measurement);
        session
            .handle(notified(poll_reply))
            .expect("the reply is taken")
    }

    fn live_sample(start: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(LIVE_NOW_SECONDS),
            measurement,
        }
    }

    #[test]
    fn refuses_a_live_measurement_the_watch_cannot_stream() {
        assert_eq!(
            live_session(LiveMeasurement::Stress).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }

    #[test]
    fn sets_the_clock_then_polls_the_realtime_data_once_bound() {
        assert_eq!(
            bound_live_session(LiveMeasurement::HeartRate).1.requests,
            vec![command(&SET_V3_TIME), command(&REALTIME_DATA_REQUEST)]
        );
    }

    #[test]
    fn streams_the_current_heart_rate_when_the_poll_is_answered() {
        assert_eq!(
            live_progress_after_poll(LiveMeasurement::HeartRate, &REALTIME_DATA_REPLY).samples,
            vec![live_sample(
                LIVE_NOW_SECONDS,
                Measurement::HeartRate { bpm: 72 }
            )]
        );
    }

    #[test]
    fn skips_a_zero_heart_rate() {
        assert_eq!(
            live_progress_after_poll(
                LiveMeasurement::HeartRate,
                &REALTIME_DATA_REPLY_WITHOUT_HEART_RATE
            )
            .samples,
            Vec::new()
        );
    }

    #[test]
    fn counts_the_steps_from_local_midnight_to_now() {
        assert_eq!(
            live_progress_after_poll(LiveMeasurement::Activity, &REALTIME_DATA_REPLY).samples,
            vec![live_sample(
                LOCAL_MIDNIGHT_SECONDS,
                Measurement::StepCount(4321)
            )]
        );
    }

    #[test]
    fn finishes_when_the_poll_is_answered() {
        assert!(live_progress_after_poll(LiveMeasurement::Activity, &REALTIME_DATA_REPLY).finished);
    }

    #[test]
    fn keeps_waiting_when_the_watch_answers_something_else() {
        assert!(!live_progress_after_poll(LiveMeasurement::Activity, &BIND_ACCEPTED).finished);
    }

    #[test]
    fn rejects_a_watch_without_its_write_characteristics() {
        let mut session = TouchGuiSession::new(CONFIG);

        assert_eq!(
            error_after(
                &mut session,
                Event::Connected {
                    characteristics: vec![SYNC_WRITE, NOTIFY],
                }
            ),
            Some(Error::MissingCharacteristic { uuid: 0x27F1 })
        );
    }

    #[test]
    fn reads_the_device_info_once_the_mtu_is_known() {
        let mut session = TouchGuiSession::new(CONFIG);
        let _ = session.handle(Event::Connected {
            characteristics: vec![SYNC_WRITE, COMMANDS_WRITE, NOTIFY],
        });

        assert_eq!(
            requests_after(&mut session, Event::MtuChanged { mtu: 247 }),
            Some(vec![command(&[0x02, 0x01])])
        );
    }

    #[test]
    fn reads_the_02_07_table_when_02_02_asks_for_it() {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&OLDER_DEVICE_INFO));
        let extended_bit_set = [0x02, 0x02, 0x00, 0x00, 0x00, 0x40];

        assert_eq!(
            requests_after(&mut session, notified(&extended_bit_set)),
            Some(vec![command(&[0x02, 0x07])])
        );
    }

    #[test]
    fn binds_after_a_02_02_table_without_the_extended_bit() {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&OLDER_DEVICE_INFO));

        assert_eq!(
            requests_after(
                &mut session,
                notified(&[0x02, 0x02, 0x00, 0x00, 0x00, 0x00])
            ),
            Some(vec![command(&BIND)])
        );
    }

    #[test]
    fn binds_after_the_02_07_table() {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&OLDER_DEVICE_INFO));
        let _ = session.handle(notified(&[0x02, 0x02, 0x00, 0x00, 0x00, 0x40]));

        assert_eq!(
            requests_after(&mut session, notified(&[0x02, 0x07, 0x00, 0x00])),
            Some(vec![command(&BIND)])
        );
    }

    #[test]
    fn fails_instead_of_binding_a_watch_that_must_update_its_firmware() {
        let mut in_update_mode = V3_DEVICE_INFO;
        in_update_mode[5] = 0x01;
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&in_update_mode));

        assert_eq!(
            error_after(&mut session, notified(&FUNCTION_TABLE_V2)),
            Some(Error::FirmwareUpdateRequired)
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_bind() {
        let mut session = session_binding(&V3_DEVICE_INFO);

        assert_eq!(
            error_after(&mut session, notified(&[0x04, 0x01, 0x02, 0x00])),
            Some(Error::BindRefused { code: 2 })
        );
    }

    #[test]
    fn sets_the_clock_without_a_zone_on_an_older_watch() {
        let mut session = session_reading_device_info();
        let _ = session.handle(notified(&OLDER_DEVICE_INFO));
        let _ = session.handle(notified(&[0x02, 0x02, 0x00, 0x00, 0x00, 0x00]));
        let mut without_zone = SET_V3_TIME;
        without_zone[14..].fill(0x00);

        assert_eq!(
            requests_after(&mut session, notified(&BIND_ACCEPTED))
                .and_then(|requests| requests.first().cloned()),
            Some(command(&without_zone))
        );
    }

    #[test]
    fn ignores_a_frame_the_step_does_not_wait_for() {
        let mut session = session_reading_device_info();

        assert_eq!(
            session.handle(notified(&BIND_ACCEPTED)).ok(),
            Some(Progress::default())
        );
    }

    const BATTERY_LEVEL: Characteristic = on(Uuid::short(0x180F), 0x2A19);
    const DAY_END: [u8; 2] = [0x08, 0xEE];
    const SPO2_TODAY_REQUEST: [u8; 19] = [
        0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x04, 0x00, 0x01, 0x00, 0x00, 0x01, 0x01,
        0x00, 0x00, 0x39, 0x00,
    ];

    const STRESS_TODAY_REQUEST: [u8; 19] = [
        0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x04, 0x00, 0x05, 0x00, 0x00, 0x10, 0x01,
        0x00, 0x00, 0xEC, 0xAC,
    ];

    fn sync(value: &[u8]) -> Request {
        write(SYNC_WRITE, value)
    }

    fn conversation_events() -> Vec<(&'static str, Event)> {
        let reply = |label, value: &[u8]| (label, notified(value));
        vec![
            (
                "connected",
                Event::Connected {
                    characteristics: vec![
                        BATTERY_LEVEL,
                        SYNC_WRITE,
                        COMMANDS_WRITE,
                        NOTIFY,
                        LOG_STREAM,
                    ],
                },
            ),
            ("subscribed", Event::Subscribed(NOTIFY)),
            ("subscribed", Event::Subscribed(LOG_STREAM)),
            ("mtu", Event::MtuChanged { mtu: 247 }),
            ("written", Event::Written(COMMANDS_WRITE)),
            reply("device info", &V3_DEVICE_INFO),
            reply("function table", &FUNCTION_TABLE_V2),
            reply("bound", &BIND_ACCEPTED),
            reply("late clock echo", &[0x03, 0x01, 0x00]),
            reply(
                "day counts",
                &[0x08, 0x01, 0x00, 0x00, 0x01, 0x03, 0x07, 0x00],
            ),
            reply(
                "data counts",
                &[
                    0x02, 0xF3, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00,
                    0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "today heart rate header",
                &[
                    0x08, 0x07, 0x01, 0x0A, 0xEA, 0x07, 0x0B, 0x1D, 0x68, 0x01, 0x3A, 0x04, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "today heart rate zones",
                &[
                    0x08, 0x07, 0x02, 0x0F, 0x6E, 0x82, 0xAA, 0x2D, 0x00, 0x14, 0x00, 0x02, 0x00,
                    0x5F, 0x3C, 0x00, 0x96, 0x05, 0x00, 0x00,
                ],
            ),
            reply(
                "today heart rate pairs",
                &[
                    0x08, 0x07, 0x03, 0x08, 0x0A, 0x3E, 0x05, 0x00, 0x0F, 0x40, 0x1E, 0x46, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply("today heart rate end", &DAY_END),
            reply("today heart rate echo", &[0x08, 0x07, 0x02]),
            reply(
                "today steps header",
                &[
                    0x08, 0x03, 0x01, 0x09, 0xEA, 0x07, 0x0B, 0x1D, 0x68, 0x01, 0x0F, 0x02, 0x03,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "today steps totals",
                &[
                    0x08, 0x03, 0x02, 0x10, 0xA4, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "today steps slots",
                &[
                    0x08, 0x03, 0x03, 0x0A, 0xE1, 0x41, 0x1D, 0x50, 0x05, 0xB0, 0x44, 0x32, 0x20,
                    0x0D, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply("today steps end", &DAY_END),
            reply("today steps echo", &[0x08, 0x03, 0x02]),
            (
                "log line",
                Event::Notified {
                    characteristic: LOG_STREAM,
                    value: vec![0x08, 0x04, 0x02],
                },
            ),
            reply(
                "today sleep header",
                &[
                    0x08, 0x04, 0x01, 0x0A, 0xEA, 0x07, 0x0B, 0x1D, 0x06, 0x1E, 0x3C, 0x00, 0x02,
                    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "today sleep totals",
                &[
                    0x08, 0x04, 0x02, 0x0B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "today sleep stages",
                &[
                    0x08, 0x04, 0x03, 0x04, 0x02, 0x28, 0x03, 0x14, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply("today sleep end", &DAY_END),
            reply("today sleep echo", &[0x08, 0x04, 0x02]),
            reply(
                "history heart rate header",
                &[
                    0x08, 0x08, 0x01, 0x0A, 0xEA, 0x07, 0x0B, 0x1C, 0x28, 0x05, 0x3A, 0x02, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "history heart rate zones",
                &[
                    0x08, 0x08, 0x02, 0x0F, 0x6E, 0x82, 0xAA, 0x2D, 0x00, 0x14, 0x00, 0x02, 0x00,
                    0x5F, 0x3C, 0x00, 0x96, 0x05, 0x00, 0x00,
                ],
            ),
            reply(
                "history heart rate pairs",
                &[
                    0x08, 0x08, 0x03, 0x04, 0x1E, 0x37, 0x14, 0x39, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply("history heart rate end", &DAY_END),
            reply("history heart rate echo", &[0x08, 0x08, 0x02]),
            reply(
                "history steps header",
                &[
                    0x08, 0x05, 0x01, 0x09, 0xEA, 0x07, 0x0B, 0x1C, 0x00, 0x00, 0x3C, 0x01, 0x03,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "history steps totals",
                &[
                    0x08, 0x05, 0x02, 0x10, 0x32, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "history steps slots",
                &[
                    0x08, 0x05, 0x03, 0x05, 0xC8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply("history steps end", &DAY_END),
            reply("history steps echo", &[0x08, 0x05, 0x02]),
            reply(
                "history sleep header",
                &[
                    0x08, 0x06, 0x01, 0x0A, 0xEA, 0x07, 0x0B, 0x1C, 0x07, 0x00, 0x1E, 0x00, 0x01,
                    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "history sleep totals",
                &[
                    0x08, 0x06, 0x02, 0x0B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply(
                "history sleep stages",
                &[
                    0x08, 0x06, 0x03, 0x02, 0x02, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
            reply("history sleep end", &DAY_END),
            reply("history sleep echo", &[0x08, 0x06, 0x02]),
            reply("camera control", &[0x07, 0x01, 0x08]),
            reply(
                "spo2 today start",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x2C, 0x00, 0x04, 0x00, 0x01, 0x00, 0x00,
                    0x01, 0x01, 0x00, 0x00, 0x01, 0x00, 0x1B, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00,
                    0xEA, 0x07, 0x0B, 0x1D, 0x00,
                ],
            ),
            reply(
                "spo2 today rest",
                &[
                    0x33, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0xDB, 0x0B, 0x6B,
                    0x61, 0x3D, 0x60, 0xC4,
                ],
            ),
            reply(
                "spo2 today acknowledged",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x0E, 0x00, 0x04, 0x00, 0x02, 0x00, 0x01,
                    0x01, 0x01, 0x5D, 0x05,
                ],
            ),
            reply(
                "spo2 history start",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x2C, 0x00, 0x04, 0x00, 0x03, 0x00, 0x00,
                    0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x1B, 0x00, 0x06, 0x00, 0x00, 0x00, 0x01,
                    0xEA, 0x07, 0x0B, 0x1C, 0x00,
                ],
            ),
            reply(
                "spo2 history rest",
                &[
                    0x33, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF0, 0x5C, 0x0B, 0x6B,
                    0x60, 0x3C, 0x3C, 0x3A,
                ],
            ),
            reply(
                "spo2 history acknowledged",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x0E, 0x00, 0x04, 0x00, 0x04, 0x00, 0x01,
                    0x01, 0x00, 0xF9, 0xD8,
                ],
            ),
            reply(
                "stress today start",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x38, 0x00, 0x04, 0x00, 0x05, 0x00, 0x00,
                    0x10, 0x01, 0x00, 0x00, 0x03, 0x00, 0x1B, 0x00, 0x12, 0x00, 0x00, 0x00, 0x00,
                    0xEA, 0x07, 0x0B, 0x1D, 0x00,
                ],
            ),
            reply(
                "stress today rest",
                &[
                    0x33, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, 0x87, 0x0B, 0x6B,
                    0x26, 0x00, 0xA4, 0x8A, 0x0B, 0x6B, 0x00, 0x00, 0x28, 0x8E, 0x0B, 0x6B, 0x65,
                    0x00, 0x23, 0xBA,
                ],
            ),
            reply(
                "stress today acknowledged",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x0E, 0x00, 0x04, 0x00, 0x06, 0x00, 0x01,
                    0x10, 0x01, 0x19, 0xBC,
                ],
            ),
            reply(
                "stress history start",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x2C, 0x00, 0x04, 0x00, 0x07, 0x00, 0x00,
                    0x10, 0x01, 0x00, 0x00, 0x01, 0x00, 0x1B, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00,
                    0xEA, 0x07, 0x0B, 0x1C, 0x00,
                ],
            ),
            reply(
                "stress history rest",
                &[
                    0x33, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF0, 0x30, 0x0A, 0x6B,
                    0x3D, 0x01, 0x8E, 0xEB,
                ],
            ),
            reply(
                "stress history acknowledged",
                &[
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x0E, 0x00, 0x04, 0x00, 0x08, 0x00, 0x01,
                    0x10, 0x00, 0x90, 0x63,
                ],
            ),
            ("written commands", Event::Written(COMMANDS_WRITE)),
            ("written sync", Event::Written(SYNC_WRITE)),
        ]
    }

    /// Plays the whole conversation; an error ends it and names the event that caused it.
    fn converse() -> Result<Vec<(&'static str, Progress)>, String> {
        let mut session = TouchGuiSession::new(CONFIG);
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
    fn conversation_subscribes_all_but_the_writes_then_asks_for_a_247_byte_mtu() {
        assert_eq!(
            progress_after("connected").map(|progress| progress.requests),
            Some(vec![
                Request::Subscribe(NOTIFY),
                Request::Subscribe(LOG_STREAM),
                Request::RequestMtu { mtu: 247 },
            ])
        );
    }

    #[test]
    fn conversation_sets_the_clock_then_starts_the_health_sync_once_bound() {
        assert_eq!(
            progress_after("bound").map(|progress| progress.requests),
            Some(vec![command(&SET_V3_TIME), sync(&[0x08, 0x01])])
        );
    }

    #[test]
    fn conversation_asks_todays_heart_rate_first_once_the_counts_are_in() {
        assert_eq!(
            progress_after("data counts").map(|progress| progress.requests),
            Some(vec![sync(&[0x08, 0x07, 0x01])])
        );
    }

    #[test]
    fn conversation_asks_the_one_history_heart_rate_day_after_todays_sleep() {
        assert_eq!(
            progress_after("today sleep echo").map(|progress| progress.requests),
            Some(vec![sync(&[0x08, 0x08, 0x01])])
        );
    }

    #[test]
    fn conversation_acknowledges_todays_steps_at_08_ee() {
        assert_eq!(
            progress_after("today steps end").map(|progress| progress.requests),
            Some(vec![sync(&[0x08, 0x03, 0x02])])
        );
    }

    #[test]
    fn conversation_asks_todays_spo2_after_the_one_history_day_it_wants() {
        assert_eq!(
            progress_after("history sleep echo").map(|progress| progress.requests),
            Some(vec![sync(&SPO2_TODAY_REQUEST)])
        );
    }

    #[test]
    fn conversation_asks_todays_stress_after_the_one_spo2_history_block_it_wants() {
        assert_eq!(
            progress_after("spo2 history acknowledged").map(|progress| progress.requests),
            Some(vec![sync(&STRESS_TODAY_REQUEST)])
        );
    }

    #[test]
    fn conversation_ends_the_sync_after_the_one_stress_history_block_it_wants() {
        assert_eq!(
            progress_after("stress history acknowledged").map(|progress| progress.requests),
            Some(vec![sync(&[0x08, 0x02])])
        );
    }

    #[test]
    fn conversation_finishes_once_the_end_is_written() {
        assert_eq!(
            progress_after("written sync").map(|progress| progress.finished),
            Some(true)
        );
    }

    #[test]
    fn conversation_ignores_what_no_step_waits_for() {
        let ignored = [
            "late clock echo",
            "log line",
            "camera control",
            "written commands",
        ];

        assert_eq!(
            ignored.map(progress_after),
            ignored.map(|_| Some(Progress::default()))
        );
    }

    #[test]
    fn conversation_turns_every_synced_record_into_samples() {
        let samples = converse().map(|transcript| {
            transcript
                .into_iter()
                .flat_map(|(_, progress)| progress.samples)
                .collect::<Vec<_>>()
        });
        let spo2 = |percent| Measurement::OxygenSaturation { percent };
        let heart_rate = |start, bpm| sample(start, start, Measurement::HeartRate { bpm });
        let resting = |start, end| sample(start, end, Measurement::RestingHeartRate { bpm: 58 });
        let slot = |start, seconds, steps, meters, joules| {
            [
                sample(start, start + seconds, Measurement::StepCount(steps)),
                sample(start, start + seconds, Measurement::Distance { meters }),
                sample(start, start + seconds, Measurement::ActiveEnergy { joules }),
            ]
        };
        let stress = |at, score| sample(at, at, Measurement::Stress { score });
        let light_sleep = |start, end| sample(start, end, Measurement::Sleep(SleepStage::Light));

        assert_eq!(
            samples,
            Ok([
                vec![
                    heart_rate(1_795_912_800, 62),
                    heart_rate(1_795_914_000, 64),
                    heart_rate(1_795_915_800, 70),
                    resting(1_795_890_600, 1_795_977_000),
                ],
                slot(1_795_912_200, 900, 120, 85, 29_288).to_vec(),
                slot(1_795_913_100, 900, 300, 210, 50_208).to_vec(),
                vec![
                    light_sleep(1_795_910_400, 1_795_912_800),
                    sample(
                        1_795_912_800,
                        1_795_914_000,
                        Measurement::Sleep(SleepStage::Deep)
                    ),
                    heart_rate(1_795_885_200, 55),
                    heart_rate(1_795_886_400, 57),
                    resting(1_795_804_200, 1_795_890_600),
                ],
                slot(1_795_804_200, 3600, 50, 0, 0).to_vec(),
                vec![
                    sample(
                        1_795_827_600,
                        1_795_829_400,
                        Measurement::Sleep(SleepStage::Light)
                    ),
                    sample(1_795_919_400, 1_795_919_400, spo2(97)),
                    sample(1_795_887_000, 1_795_887_000, spo2(96)),
                    stress(1_795_897_800, 38),
                    stress(1_795_810_200, 61),
                ],
            ]
            .concat())
        );
    }
}
