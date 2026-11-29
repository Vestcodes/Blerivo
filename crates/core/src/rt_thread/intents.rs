use serde_json::{Value, json};

use super::json::{parse_json, python_json};
use super::{Error, Ubjson, decode_ubjson, encode_request, encode_response, encode_ubjson};
use crate::time::UnixSeconds;

const MESSAGE_TO_WATCH: &str = "msg_recv_ubjson";
const PHONE: &str = "phone";
const MESSAGE_TAG: &str = "message";
const DELIVERED: i64 = 205;
const SLICE_KEPT: u8 = 204;
const MESSAGE_COMPLETE: u8 = 205;
const NOTIFICATION_TASK: i64 = -1;
const ACCOUNT_SET_ID: u32 = 20_700;
const ACCOUNT_RESET: i64 = 20_701;
const BATTERY: u32 = 20_300;
const SLEEP_REFRESH: i64 = 30_100;
const STRESS_MEASURE: u32 = 30_200;
const STRESS_REPORT: i64 = 30_204;
const FITNESS_SYNC: u32 = 30_300;
const HEART_RATE_LIVE_CONFIG: u32 = 30_500;
const HEART_RATE_PUSH: i64 = 30_501;
const HEART_RATE_LIVE: i64 = 30_503;
const ACTIVITY_REFRESH: i64 = 30_600;
const SPO2_MEASURE: u32 = 30_700;
const SPO2_LIVE: i64 = 30_701;
const SPO2_REPORT: i64 = 30_702;
const WORKOUT_FINISHED: i64 = 10_105;
const CHARGING: i64 = 1;
const FULL: i64 = 2;

/// A watch app the phone addresses by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchApp {
    Settings,
    Launcher,
    ActiveRecord,
    HeartRate,
    BloodOxygen,
    Pressure,
}

impl WatchApp {
    fn id(self) -> &'static str {
        match self {
            WatchApp::Settings => "com.realthread.Settings",
            WatchApp::Launcher => "launcher",
            WatchApp::ActiveRecord => "com.realthread.ActiveRecord",
            WatchApp::HeartRate => "com.realthread.Heartrate",
            WatchApp::BloodOxygen => "com.realthread.BloodOxygen",
            WatchApp::Pressure => "com.realthread.Pressure",
        }
    }
}

/// An intent for a watch app; `task_id` -1 asks for no reply.
#[derive(Debug, Clone, PartialEq)]
pub struct AppMessage {
    pub app: WatchApp,
    pub intent: u32,
    pub data: Value,
    pub task_id: i32,
}

impl AppMessage {
    /// Gives the watch the app's user id, in clear, on every connect.
    pub fn set_account_id(user_id: &str, task_id: i32) -> AppMessage {
        AppMessage {
            app: WatchApp::Settings,
            intent: ACCOUNT_SET_ID,
            data: json!({"accountUuid": user_id}),
            task_id,
        }
    }

    pub fn battery_query(task_id: i32) -> AppMessage {
        AppMessage::empty(WatchApp::Launcher, BATTERY, task_id)
    }

    /// Asks the activity app to flush its data before the time series are read.
    pub fn fitness_sync(task_id: i32) -> AppMessage {
        AppMessage::empty(WatchApp::ActiveRecord, FITNESS_SYNC, task_id)
    }

    pub fn spo2_measurement(enabled: bool, task_id: i32) -> AppMessage {
        AppMessage::switch(WatchApp::BloodOxygen, SPO2_MEASURE, enabled, task_id)
    }

    pub fn stress_measurement(enabled: bool, task_id: i32) -> AppMessage {
        AppMessage::switch(WatchApp::Pressure, STRESS_MEASURE, enabled, task_id)
    }

    /// Live heart-rate reporting; the facts name a `speak` flag without saying what it does.
    pub fn live_heart_rate(enabled: bool, speak: bool) -> AppMessage {
        AppMessage {
            app: WatchApp::HeartRate,
            intent: HEART_RATE_LIVE_CONFIG,
            data: json!({"enable": u8::from(enabled), "speak": u8::from(speak)}),
            task_id: -1,
        }
    }

    fn empty(app: WatchApp, intent: u32, task_id: i32) -> AppMessage {
        AppMessage {
            app,
            intent,
            data: json!({}),
            task_id,
        }
    }

    fn switch(app: WatchApp, intent: u32, enabled: bool, task_id: i32) -> AppMessage {
        AppMessage {
            app,
            intent,
            data: json!({"enable": u8::from(enabled)}),
            task_id,
        }
    }
}

/// The message text cut into `slice_size`-byte slices (block size less 196), each the input of one call.
pub fn app_message_slices(
    message: &AppMessage,
    slice_size: usize,
    sent_at_ms: u64,
) -> Vec<Vec<u8>> {
    let text = python_json(&json!({
        "intent": message.intent,
        "data": message.data,
        "taskId": message.task_id,
    }));
    let total = text.len();
    let mut sent = 0;
    text.chunks(slice_size.max(1))
        .map(|slice| {
            sent += slice.len();
            let content = Ubjson::object(vec![
                ("app", Ubjson::String(message.app.id().to_owned())),
                ("total", integer(total)),
                ("index", integer(sent)),
                (
                    "timestamp",
                    Ubjson::Integer(i64::try_from(sent_at_ms).unwrap_or(i64::MAX)),
                ),
                ("msg", Ubjson::Bytes(slice.to_vec())),
            ]);
            let envelope = Ubjson::object(vec![
                ("from", Ubjson::String(PHONE.to_owned())),
                ("to", Ubjson::String(message.app.id().to_owned())),
                (
                    "body",
                    Ubjson::object(vec![
                        ("tag", Ubjson::String(MESSAGE_TAG.to_owned())),
                        ("content", content),
                    ]),
                ),
            ]);
            encode_ubjson(&envelope)
        })
        .collect()
}

/// One slice as a `msg_recv_ubjson` call; the phone sends the next slice once the watch keeps this one.
pub fn app_message_request(packet_id: u8, slice: &[u8]) -> Vec<u8> {
    encode_request(packet_id, MESSAGE_TO_WATCH, slice)
}

fn integer(count: usize) -> Ubjson {
    Ubjson::Integer(i64::try_from(count).unwrap_or(i64::MAX))
}

/// True when the watch took the slice; anything else stops the send.
pub fn decode_slice_delivery(output: &[u8]) -> Result<bool, Error> {
    Ok(decode_ubjson(output)?.as_i64() == Some(DELIVERED))
}

/// A message from a watch app, joined from its slices.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchMessage {
    pub intent: i64,
    pub task_id: i64,
    pub data: Value,
}

/// Joins the slices of `msg_send_ubjson` calls until `index` reaches `total`.
#[derive(Debug, Default)]
pub struct WatchMessageAssembler {
    pending: Vec<u8>,
}

impl WatchMessageAssembler {
    pub fn push(&mut self, input: &[u8]) -> Result<Option<WatchMessage>, Error> {
        let envelope = decode_ubjson(input)?;
        let content = envelope
            .get("body")
            .and_then(|body| body.get("content"))
            .ok_or(Error::MissingMember { name: "content" })?;
        let Some(Ubjson::Bytes(slice)) = content.get("msg") else {
            return Err(Error::MissingMember { name: "msg" });
        };
        self.pending.extend_from_slice(slice);
        let index = count_member(content, "index")?;
        let total = count_member(content, "total")?;
        if index < total {
            return Ok(None);
        }
        let message = std::mem::take(&mut self.pending);
        decode_watch_message(&message).map(Some)
    }
}

fn count_member(content: &Ubjson, name: &'static str) -> Result<i64, Error> {
    content
        .get(name)
        .and_then(Ubjson::as_i64)
        .ok_or(Error::MissingMember { name })
}

/// The joined bytes are UBJSON: either the message object or its JSON text.
fn decode_watch_message(bytes: &[u8]) -> Result<WatchMessage, Error> {
    let value = match decode_ubjson(bytes)? {
        Ubjson::String(text) => parse_json(text.as_bytes())?,
        other => ubjson_to_json(&other),
    };
    Ok(WatchMessage {
        intent: json_member(&value, "intent")?,
        task_id: value
            .get("taskId")
            .and_then(Value::as_i64)
            .unwrap_or(NOTIFICATION_TASK),
        data: value.get("data").cloned().unwrap_or(Value::Null),
    })
}

fn ubjson_to_json(value: &Ubjson) -> Value {
    match value {
        Ubjson::Null => Value::Null,
        Ubjson::Bool(flag) => Value::Bool(*flag),
        Ubjson::Integer(number) => Value::from(*number),
        Ubjson::Float(number) => Value::from(*number),
        Ubjson::String(text) => Value::String(text.clone()),
        Ubjson::Bytes(bytes) => Value::from(bytes.clone()),
        Ubjson::Array(items) => Value::Array(items.iter().map(ubjson_to_json).collect()),
        Ubjson::Object(members) => Value::Object(
            members
                .iter()
                .map(|(key, member)| (key.clone(), ubjson_to_json(member)))
                .collect(),
        ),
    }
}

/// The phone's answer to a slice that does not finish the message.
pub fn slice_kept_response(packet_id: u8) -> Vec<u8> {
    encode_response(packet_id, &[SLICE_KEPT])
}

/// The phone's answer once the whole message is in.
pub fn message_received_response(packet_id: u8) -> Vec<u8> {
    encode_response(packet_id, &[MESSAGE_COMPLETE])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeState {
    Idle,
    Charging,
    Full,
}

/// What a watch message reports; replies to phone requests and unknown intents stay `Other`.
#[derive(Debug, Clone, PartialEq)]
pub enum WatchEvent {
    Battery {
        percent: i64,
        charge: ChargeState,
    },
    LiveSpo2 {
        percent: i64,
    },
    Spo2Result {
        percent: i64,
        at: Option<UnixSeconds>,
    },
    StressResult {
        score: i64,
        grade: Option<i64>,
    },
    LiveHeartRate {
        bpm: i64,
    },
    HeartRate {
        bpm: i64,
        at: Option<UnixSeconds>,
    },
    ActivityRefreshed,
    SleepRefreshed,
    WorkoutFinished(Value),
    AccountReset,
    Other(WatchMessage),
}

pub fn watch_event(message: WatchMessage) -> Result<WatchEvent, Error> {
    let data = &message.data;
    Ok(match message.intent {
        intent if intent == i64::from(BATTERY) => WatchEvent::Battery {
            percent: json_member(data, "battery")?,
            charge: match data.get("chargeState").and_then(Value::as_i64) {
                Some(CHARGING) => ChargeState::Charging,
                Some(FULL) => ChargeState::Full,
                _ => ChargeState::Idle,
            },
        },
        SPO2_LIVE => WatchEvent::LiveSpo2 {
            percent: json_member(data, "bloodOxygen")?,
        },
        SPO2_REPORT => WatchEvent::Spo2Result {
            percent: json_member(data, "bloodOxygen")?,
            at: optional_seconds(data, "timestamp"),
        },
        STRESS_REPORT => WatchEvent::StressResult {
            score: json_member(data, "score")?,
            grade: data.get("grade").and_then(Value::as_i64),
        },
        HEART_RATE_LIVE => WatchEvent::LiveHeartRate {
            bpm: json_member(data, "heartRate")?,
        },
        HEART_RATE_PUSH => WatchEvent::HeartRate {
            bpm: json_member(data, "heart")?,
            at: optional_seconds(data, "timestamp"),
        },
        ACTIVITY_REFRESH => WatchEvent::ActivityRefreshed,
        SLEEP_REFRESH => WatchEvent::SleepRefreshed,
        WORKOUT_FINISHED => WatchEvent::WorkoutFinished(data.clone()),
        ACCOUNT_RESET => WatchEvent::AccountReset,
        _ => WatchEvent::Other(message),
    })
}

fn optional_seconds(data: &Value, name: &str) -> Option<UnixSeconds> {
    data.get(name)
        .and_then(Value::as_u64)
        .and_then(|seconds| u32::try_from(seconds).ok())
        .map(UnixSeconds)
}

fn json_member(value: &Value, name: &'static str) -> Result<i64, Error> {
    value
        .get(name)
        .and_then(Value::as_i64)
        .ok_or(Error::MissingMember { name })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(slice: &[u8]) -> Ubjson {
        decode_ubjson(slice).expect("valid UBJSON")
    }

    fn incoming(slice: &[u8], index: i64, total: i64) -> Vec<u8> {
        encode_ubjson(&Ubjson::object(vec![(
            "body",
            Ubjson::object(vec![
                ("tag", Ubjson::String("message".to_owned())),
                (
                    "content",
                    Ubjson::object(vec![
                        ("app", Ubjson::String("local.control".to_owned())),
                        ("total", Ubjson::Integer(total)),
                        ("index", Ubjson::Integer(index)),
                        ("msg", Ubjson::Bytes(slice.to_vec())),
                    ]),
                ),
            ]),
        )]))
    }

    fn message(intent: i64, data: Value) -> WatchMessage {
        WatchMessage {
            intent,
            task_id: -1,
            data,
        }
    }

    #[test]
    fn wraps_the_account_id_for_the_settings_app() {
        let slices = app_message_slices(&AppMessage::set_account_id("u-42", 7), 4_000, 1_000);
        let content = envelope(&slices[0])
            .get("body")
            .and_then(|body| body.get("content"))
            .cloned();

        assert_eq!(
            content,
            Some(Ubjson::object(vec![
                ("app", Ubjson::String("com.realthread.Settings".to_owned())),
                ("total", Ubjson::Integer(63)),
                ("index", Ubjson::Integer(63)),
                ("timestamp", Ubjson::Integer(1_000)),
                (
                    "msg",
                    Ubjson::Bytes(
                        br#"{"data": {"accountUuid": "u-42"}, "intent": 20700, "taskId": 7}"#
                            .to_vec()
                    )
                ),
            ]))
        );
    }

    #[test]
    fn addresses_the_envelope_from_the_phone_to_the_app() {
        let slices = app_message_slices(&AppMessage::battery_query(1), 4_000, 0);
        let envelope = envelope(&slices[0]);

        assert_eq!(
            (
                envelope.get("from").and_then(Ubjson::as_str),
                envelope.get("to").and_then(Ubjson::as_str),
                envelope
                    .get("body")
                    .and_then(|body| body.get("tag"))
                    .and_then(Ubjson::as_str)
            ),
            (Some("phone"), Some("launcher"), Some("message"))
        );
    }

    #[test]
    fn cuts_a_long_message_into_numbered_slices() {
        let slices = app_message_slices(&AppMessage::fitness_sync(3), 20, 0);
        let indexes: Vec<_> = slices
            .iter()
            .map(|slice| {
                envelope(slice)
                    .get("body")
                    .and_then(|body| body.get("content"))
                    .and_then(|content| content.get("index"))
                    .and_then(Ubjson::as_i64)
            })
            .collect();

        assert_eq!(indexes, vec![Some(20), Some(40), Some(42)]);
    }

    #[test]
    fn sends_a_slice_as_a_msg_recv_ubjson_call() {
        assert_eq!(
            app_message_request(0xFF, b"{}"),
            [
                &[0x01, 0x00, 0x01, 0xFF, 0x10][..],
                b"msg_recv_ubjson\x00\x01{}"
            ]
            .concat()
        );
    }

    #[test]
    fn builds_the_measurement_and_live_switches() {
        let messages = [
            AppMessage::spo2_measurement(true, 1),
            AppMessage::stress_measurement(false, 2),
            AppMessage::live_heart_rate(true, false),
        ]
        .map(|message| (message.app, message.intent, message.data));

        assert_eq!(
            messages,
            [
                (WatchApp::BloodOxygen, 30_700, json!({"enable": 1})),
                (WatchApp::Pressure, 30_200, json!({"enable": 0})),
                (
                    WatchApp::HeartRate,
                    30_500,
                    json!({"enable": 1, "speak": 0})
                ),
            ]
        );
    }

    #[test]
    fn names_every_watch_app() {
        let ids = [WatchApp::ActiveRecord, WatchApp::HeartRate].map(WatchApp::id);

        assert_eq!(
            ids,
            ["com.realthread.ActiveRecord", "com.realthread.Heartrate"]
        );
    }

    #[test]
    fn reads_a_delivered_slice() {
        assert_eq!(decode_slice_delivery(&[b'U', 0xCD]), Ok(true));
    }

    #[test]
    fn reads_a_failed_slice() {
        assert_eq!(decode_slice_delivery(&[b'U', 0xCC]), Ok(false));
    }

    #[test]
    fn joins_watch_slices_into_one_message() {
        let text = br#"{"intent": 20300, "taskId": -1, "data": {"battery": 80}}"#;
        let ubjson_text = encode_ubjson(&Ubjson::String(String::from_utf8(text.to_vec()).unwrap()));
        let mut assembler = WatchMessageAssembler::default();
        let first = assembler.push(&incoming(&ubjson_text[..10], 10, ubjson_text.len() as i64));
        let last = assembler.push(&incoming(
            &ubjson_text[10..],
            ubjson_text.len() as i64,
            ubjson_text.len() as i64,
        ));

        assert_eq!(
            (first, last),
            (
                Ok(None),
                Ok(Some(WatchMessage {
                    intent: 20_300,
                    task_id: -1,
                    data: json!({"battery": 80})
                }))
            )
        );
    }

    #[test]
    fn reads_a_message_sent_as_a_ubjson_object() {
        let object = encode_ubjson(&Ubjson::object(vec![
            ("intent", Ubjson::Integer(30_600)),
            ("taskId", Ubjson::Integer(-1)),
        ]));

        assert_eq!(
            WatchMessageAssembler::default().push(&incoming(&object, 1, 1)),
            Ok(Some(message(30_600, Value::Null)))
        );
    }

    #[test]
    fn rejects_a_slice_without_its_bytes() {
        let input = encode_ubjson(&Ubjson::object(vec![(
            "body",
            Ubjson::object(vec![("content", Ubjson::object(vec![]))]),
        )]));

        assert_eq!(
            WatchMessageAssembler::default().push(&input),
            Err(Error::MissingMember { name: "msg" })
        );
    }

    #[test]
    fn rejects_a_call_without_content() {
        let input = encode_ubjson(&Ubjson::object(vec![]));

        assert_eq!(
            WatchMessageAssembler::default().push(&input),
            Err(Error::MissingMember { name: "content" })
        );
    }

    #[test]
    fn answers_slices_and_complete_messages() {
        assert_eq!(
            (slice_kept_response(0x30), message_received_response(0x31)),
            (
                vec![0x01, 0x00, 0x01, 0x30, 0x40, 0xCC],
                vec![0x01, 0x00, 0x01, 0x31, 0x40, 0xCD]
            )
        );
    }

    #[test]
    fn reads_a_charging_battery() {
        assert_eq!(
            watch_event(message(20_300, json!({"battery": 55, "chargeState": 1}))),
            Ok(WatchEvent::Battery {
                percent: 55,
                charge: ChargeState::Charging
            })
        );
    }

    #[test]
    fn reads_full_and_idle_charge_states() {
        let states = [
            json!({"battery": 100, "chargeState": 2}),
            json!({"battery": 9}),
        ]
        .map(|data| watch_event(message(20_300, data)));

        assert_eq!(
            states,
            [
                Ok(WatchEvent::Battery {
                    percent: 100,
                    charge: ChargeState::Full
                }),
                Ok(WatchEvent::Battery {
                    percent: 9,
                    charge: ChargeState::Idle
                })
            ]
        );
    }

    #[test]
    fn reads_every_measurement_event() {
        let events = [
            message(30_701, json!({"bloodOxygen": 96})),
            message(
                30_702,
                json!({"bloodOxygen": 97, "timestamp": 1_795_939_200}),
            ),
            message(30_204, json!({"score": 40, "grade": 2})),
            message(30_503, json!({"heartRate": 70})),
            message(30_501, json!({"heart": 72, "timestamp": 1_795_939_200})),
        ]
        .map(watch_event);

        assert_eq!(
            events,
            [
                Ok(WatchEvent::LiveSpo2 { percent: 96 }),
                Ok(WatchEvent::Spo2Result {
                    percent: 97,
                    at: Some(UnixSeconds(1_795_939_200))
                }),
                Ok(WatchEvent::StressResult {
                    score: 40,
                    grade: Some(2)
                }),
                Ok(WatchEvent::LiveHeartRate { bpm: 70 }),
                Ok(WatchEvent::HeartRate {
                    bpm: 72,
                    at: Some(UnixSeconds(1_795_939_200))
                }),
            ]
        );
    }

    #[test]
    fn reads_the_notices() {
        let events = [
            message(30_600, Value::Null),
            message(30_100, Value::Null),
            message(10_105, json!({"recordId": 3})),
            message(20_701, json!({"state": 0})),
            message(1, Value::Null),
        ]
        .map(watch_event);

        assert_eq!(
            events,
            [
                Ok(WatchEvent::ActivityRefreshed),
                Ok(WatchEvent::SleepRefreshed),
                Ok(WatchEvent::WorkoutFinished(json!({"recordId": 3}))),
                Ok(WatchEvent::AccountReset),
                Ok(WatchEvent::Other(message(1, Value::Null))),
            ]
        );
    }

    #[test]
    fn rejects_an_event_without_its_value() {
        assert_eq!(
            watch_event(message(30_503, json!({}))),
            Err(Error::MissingMember { name: "heartRate" })
        );
    }
}
