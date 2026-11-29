use serde_json::{Value, json};

use super::json::{parse_json, python_json};
use super::{Error, encode_request};
use crate::time::{LocalDate, UnixSeconds, UtcOffset};

const LINK_UP_2: &str = "_link_up2";
const TIME_SYNC: &str = "time_sync_svc";
const STORAGE_SET: &str = "svc_systemstorage_set";
const STORAGE_GET: &str = "svc_systemstorage_get";
const ENV_GET: &str = "svc_env_get";
const PHONE_STACK_VERSION: u32 = 0x10400;
const MINUTES_PER_HOUR: i16 = 60;
const SYSTEM_VERSION: &str = "systemVersion";
const TODAY_HEART_RATE: &str = "heartrate.hrTodayLimitObject";
const RESTING_HEART_RATE: &str = "restingHeartRate";
const UNREADABLE_KEY: &str = "key was get value failed";
const IDENTITY_KEYS: [&str; 5] = [
    "device_product",
    "device_brand",
    "device_color",
    "device_sn",
    "device_addr",
];
const YEAR_SHIFT: u32 = 10_000;
const MONTH_SHIFT: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sex {
    Male = 0,
    Other = 1,
}

/// Height and weight as NoiseFit stores them; the facts infer, but don't state, cm and kg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserProfile {
    pub height: u32,
    pub weight: u32,
    pub sex: Sex,
    pub birthday: LocalDate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitSystem {
    Metric = 0,
    Imperial = 1,
}

/// All-day measurement and reminder switches kept in system storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitoringSwitch {
    ContinuousHeartRate,
    AutomaticHeartRate,
    AutomaticStress,
    StressReminder,
    AutomaticBloodOxygen,
    SedentaryReminder,
}

impl MonitoringSwitch {
    fn key(self) -> &'static str {
        match self {
            MonitoringSwitch::ContinuousHeartRate => "heartContinuousRate",
            MonitoringSwitch::AutomaticHeartRate => "heartAutoRate",
            MonitoringSwitch::AutomaticStress => "stressAutoRate",
            MonitoringSwitch::StressReminder => "stressRemind",
            MonitoringSwitch::AutomaticBloodOxygen => "bloodOxygenAutoRate",
            MonitoringSwitch::SedentaryReminder => "sedentaryRemindEnable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub product: Option<String>,
    pub brand: Option<String>,
    pub color: Option<String>,
    pub serial_number: Option<String>,
    pub address: Option<String>,
}

/// The second link-up step: the phone stack version, 0x10400.
pub fn link_up_2_request(packet_id: u8) -> Vec<u8> {
    json_request(
        packet_id,
        LINK_UP_2,
        &json!({"version": PHONE_STACK_VERSION}),
    )
}

/// The clock for firmware newer than 2.4.0: Unix time and the offset split into hours and minutes.
pub fn time_sync_request(packet_id: u8, now: UnixSeconds, offset: UtcOffset) -> Vec<u8> {
    let (hours, minutes) = split_offset(offset);
    json_request(
        packet_id,
        TIME_SYNC,
        &json!({"timestamp": now.0, "timezone": hours, "minute_offset": minutes}),
    )
}

/// Stored after a clock sync so the watch keeps the same time record.
pub fn store_clock_request(packet_id: u8, now: UnixSeconds, offset: UtcOffset) -> Vec<u8> {
    let (hours, minutes) = split_offset(offset);
    storage_set(
        packet_id,
        json!({"timestamp": now.0, "zone": hours, "offset": minutes}),
    )
}

pub fn store_user_profile_request(packet_id: u8, profile: UserProfile) -> Vec<u8> {
    let birthday = u32::from(profile.birthday.year) * YEAR_SHIFT
        + u32::from(profile.birthday.month) * MONTH_SHIFT
        + u32::from(profile.birthday.day);
    storage_set(
        packet_id,
        json!({"userPhysicalInfo": {
            "height": profile.height,
            "weight": profile.weight,
            "gender": profile.sex as u8,
            "birthday": birthday
        }}),
    )
}

pub fn store_units_request(packet_id: u8, units: UnitSystem) -> Vec<u8> {
    storage_set(packet_id, json!({"unitLength": units as u8}))
}

pub fn store_monitoring_request(packet_id: u8, switch: MonitoringSwitch, enabled: bool) -> Vec<u8> {
    storage_set(packet_id, json!({switch.key(): u8::from(enabled)}))
}

pub fn firmware_version_request(packet_id: u8) -> Vec<u8> {
    json_request(packet_id, STORAGE_GET, &json!({"keys": [SYSTEM_VERSION]}))
}

pub fn today_heart_rate_request(packet_id: u8) -> Vec<u8> {
    json_request(packet_id, STORAGE_GET, &json!({"keys": [TODAY_HEART_RATE]}))
}

pub fn device_identity_request(packet_id: u8) -> Vec<u8> {
    json_request(packet_id, ENV_GET, &json!({"keys": IDENTITY_KEYS}))
}

/// The firmware version without spaces, or `None` when the watch cannot read it.
pub fn decode_firmware_version(output: &[u8]) -> Result<Option<String>, Error> {
    let reply = parse_json(output)?;
    Ok(reply
        .get(SYSTEM_VERSION)
        .and_then(Value::as_str)
        .filter(|version| *version != UNREADABLE_KEY)
        .map(|version| version.replace(' ', "")))
}

/// Today's resting heart rate in bpm, or `None` when the watch has none (the key is unreadable or the rate is 0).
pub fn decode_resting_heart_rate(output: &[u8]) -> Result<Option<u8>, Error> {
    let reply = parse_json(output)?;
    let Some(today) = reply.get(TODAY_HEART_RATE) else {
        return Ok(None);
    };
    let today = match today {
        Value::String(text) if text == UNREADABLE_KEY => return Ok(None),
        Value::String(text) => parse_json(text.as_bytes())?,
        object => object.clone(),
    };
    let Some(bpm) = today.get(RESTING_HEART_RATE).and_then(Value::as_u64) else {
        return Ok(None);
    };
    match u8::try_from(bpm) {
        Ok(0) => Ok(None),
        Ok(bpm) => Ok(Some(bpm)),
        Err(_) => Err(Error::MemberOutOfRange {
            name: RESTING_HEART_RATE,
        }),
    }
}

pub fn decode_device_identity(output: &[u8]) -> Result<DeviceIdentity, Error> {
    let reply = parse_json(output)?;
    let text = |key: &str| reply.get(key).and_then(Value::as_str).map(str::to_owned);
    Ok(DeviceIdentity {
        product: text(IDENTITY_KEYS[0]),
        brand: text(IDENTITY_KEYS[1]),
        color: text(IDENTITY_KEYS[2]),
        serial_number: text(IDENTITY_KEYS[3]),
        address: text(IDENTITY_KEYS[4]),
    })
}

/// Whole hours and the remaining minutes, both truncated toward zero as Java's `/` and `%` do.
fn split_offset(offset: UtcOffset) -> (i16, i16) {
    (
        offset.minutes / MINUTES_PER_HOUR,
        offset.minutes % MINUTES_PER_HOUR,
    )
}

fn storage_set(packet_id: u8, values: Value) -> Vec<u8> {
    json_request(packet_id, STORAGE_SET, &json!({"values": values}))
}

fn json_request(packet_id: u8, service: &str, input: &Value) -> Vec<u8> {
    encode_request(packet_id, service, &python_json(input))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026_08_00: UnixSeconds = UnixSeconds(1_795_939_200);

    fn input(request: &[u8], service: &str) -> String {
        String::from_utf8(request[5 + service.len() + 2..].to_vec()).expect("requests are text")
    }

    #[test]
    fn reproduces_the_documented_link_up_2_packet() {
        assert_eq!(
            link_up_2_request(0x02),
            [
                &[0x01, 0x00, 0x01, 0x02, 0x10][..],
                b"_link_up2\x00\x01{\"version\": 66560}"
            ]
            .concat()
        );
    }

    #[test]
    fn splits_the_india_offset_into_hours_and_minutes() {
        assert_eq!(
            input(
                &time_sync_request(0, NOVEMBER_29_2026_08_00, INDIA),
                TIME_SYNC
            ),
            r#"{"minute_offset": 30, "timestamp": 1795939200, "timezone": 5}"#
        );
    }

    #[test]
    fn truncates_a_negative_offset_toward_zero() {
        assert_eq!(split_offset(UtcOffset { minutes: -210 }), (-3, -30));
    }

    #[test]
    fn stores_the_clock_record() {
        assert_eq!(
            input(
                &store_clock_request(0, NOVEMBER_29_2026_08_00, INDIA),
                STORAGE_SET
            ),
            r#"{"values": {"offset": 30, "timestamp": 1795939200, "zone": 5}}"#
        );
    }

    #[test]
    fn stores_the_profile_with_a_numeric_birthday() {
        let profile = UserProfile {
            height: 170,
            weight: 65,
            sex: Sex::Other,
            birthday: LocalDate {
                year: 1990,
                month: 1,
                day: 15,
            },
        };

        assert_eq!(
            input(&store_user_profile_request(0, profile), STORAGE_SET),
            r#"{"values": {"userPhysicalInfo": {"birthday": 19900115, "gender": 1, "height": 170, "weight": 65}}}"#
        );
    }

    #[test]
    fn stores_the_unit_system() {
        assert_eq!(
            input(&store_units_request(0, UnitSystem::Imperial), STORAGE_SET),
            r#"{"values": {"unitLength": 1}}"#
        );
    }

    #[test]
    fn stores_a_monitoring_switch() {
        assert_eq!(
            input(
                &store_monitoring_request(0, MonitoringSwitch::AutomaticBloodOxygen, true),
                STORAGE_SET
            ),
            r#"{"values": {"bloodOxygenAutoRate": 1}}"#
        );
    }

    #[test]
    fn names_every_monitoring_switch() {
        let keys = [
            MonitoringSwitch::ContinuousHeartRate,
            MonitoringSwitch::AutomaticHeartRate,
            MonitoringSwitch::AutomaticStress,
            MonitoringSwitch::StressReminder,
            MonitoringSwitch::SedentaryReminder,
        ]
        .map(MonitoringSwitch::key);

        assert_eq!(
            keys,
            [
                "heartContinuousRate",
                "heartAutoRate",
                "stressAutoRate",
                "stressRemind",
                "sedentaryRemindEnable"
            ]
        );
    }

    #[test]
    fn asks_for_the_firmware_version_and_identity_keys() {
        let inputs = (
            input(&firmware_version_request(0), STORAGE_GET),
            input(&device_identity_request(0), ENV_GET),
        );

        assert_eq!(
            inputs,
            (
                r#"{"keys": ["systemVersion"]}"#.to_owned(),
                r#"{"keys": ["device_product", "device_brand", "device_color", "device_sn", "device_addr"]}"#
                    .to_owned()
            )
        );
    }

    #[test]
    fn strips_spaces_from_the_firmware_version() {
        assert_eq!(
            decode_firmware_version(br#"{"systemVersion": "V 2.4.2"}"#),
            Ok(Some("V2.4.2".to_owned()))
        );
    }

    #[test]
    fn reads_an_unreadable_firmware_version_as_none() {
        assert_eq!(
            decode_firmware_version(br#"{"systemVersion": "key was get value failed"}"#),
            Ok(None)
        );
    }

    #[test]
    fn decodes_the_device_identity() {
        let reply = br#"{"device_product": "P1", "device_brand": "B", "device_sn": "SN9", "device_addr": "AA:BB"}"#;

        assert_eq!(
            decode_device_identity(reply),
            Ok(DeviceIdentity {
                product: Some("P1".to_owned()),
                brand: Some("B".to_owned()),
                color: None,
                serial_number: Some("SN9".to_owned()),
                address: Some("AA:BB".to_owned())
            })
        );
    }

    #[test]
    fn rejects_an_identity_reply_that_is_not_json() {
        assert_eq!(decode_device_identity(b"nope"), Err(Error::InvalidJson));
    }

    #[test]
    fn reproduces_the_documented_today_heart_rate_request() {
        assert_eq!(
            input(&today_heart_rate_request(0x00), STORAGE_GET),
            r#"{"keys": ["heartrate.hrTodayLimitObject"]}"#
        );
    }

    #[test]
    fn reads_the_resting_rate_from_a_json_object() {
        let reply = br#"{"heartrate.hrTodayLimitObject": {"averageHeartRate": 70, "maxHeartRate": 120, "minHeartRate": 50, "restingHeartRate": 58}}"#;

        assert_eq!(decode_resting_heart_rate(reply), Ok(Some(58)));
    }

    #[test]
    fn reads_the_resting_rate_from_json_text() {
        let reply = br#"{"heartrate.hrTodayLimitObject": "{\"restingHeartRate\": 61}"}"#;

        assert_eq!(decode_resting_heart_rate(reply), Ok(Some(61)));
    }

    #[test]
    fn skips_a_resting_rate_of_zero() {
        let reply = br#"{"heartrate.hrTodayLimitObject": {"restingHeartRate": 0}}"#;

        assert_eq!(decode_resting_heart_rate(reply), Ok(None));
    }

    #[test]
    fn skips_an_unreadable_resting_rate_key() {
        let reply = br#"{"heartrate.hrTodayLimitObject": "key was get value failed"}"#;

        assert_eq!(decode_resting_heart_rate(reply), Ok(None));
    }

    #[test]
    fn skips_a_reply_without_the_key() {
        assert_eq!(decode_resting_heart_rate(b"{}"), Ok(None));
    }

    #[test]
    fn rejects_a_resting_rate_above_a_byte() {
        let reply = br#"{"heartrate.hrTodayLimitObject": {"restingHeartRate": 300}}"#;

        assert_eq!(
            decode_resting_heart_rate(reply),
            Err(Error::MemberOutOfRange {
                name: "restingHeartRate"
            })
        );
    }
}
