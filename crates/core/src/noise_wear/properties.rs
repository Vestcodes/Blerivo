use super::clock::decode_time_zone;
use super::{Cmd, Error, Request, TimeZone};
use crate::protobuf::{
    decode_fields, encode_bytes_field, encode_fixed32_field, encode_varint_field, find_all_bytes,
    find_bytes, find_varint,
};
use crate::ryeex_family::number;
use crate::time::UnixSeconds;

const PROP_ID_FIELD: u32 = 1;
const PROP_VALUE_FIELD: u32 = 2;
const PROP_GET_IDS_FIELD: u32 = 1;
const PROP_GET_VALUES_FIELD: u32 = 1;
const GENDER_FIELD: u32 = 1;
const HEIGHT_FIELD: u32 = 2;
const WEIGHT_FIELD: u32 = 3;
const AGE_FIELD: u32 = 5;
const ENABLE_FIELD: u32 = 1;
const GOAL_STEP_FIELD: u32 = 2;
const GOAL_DISTANCE_FIELD: u32 = 3;
const GOAL_CALORIES_FIELD: u32 = 4;
const GOAL_DURATION_FIELD: u32 = 5;
const HEART_RATE_MAX_FIELD: u32 = 3;
const HEART_RATE_MIN_FIELD: u32 = 4;
const MONITOR_DATA_TYPE_FIELD: u32 = 1;
const BATTERY_FIELD: u32 = 1;
const LAST_CHARGE_TIME_FIELD: u32 = 2;
const LOCAL_TIMESTAMP_FIELD: u32 = 1;
const LOCAL_TIME_ZONE_FIELD: u32 = 2;
const USER_PROFILE: u64 = 1;
const MONITOR_REAL_TIME_DATA: u64 = 200;
const HEALTH_SETTING_AUTO_HEART_RATE: u64 = 201;
const HEALTH_SETTING_GOAL: u64 = 203;
const HEALTH_SETTING_AUTO_STRESS: u64 = 207;
const DEVICE_PROPERTY_BATTERY: u64 = 400;
const HEALTH_ACTIVITIES: u64 = 1;
const SPORT_RECORD: u64 = 2;
const ENABLED: u64 = 1;
const DISABLED: u64 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gender {
    Male,
    Female,
    Unknown,
    Secret,
}

impl Gender {
    fn code(self) -> u64 {
        match self {
            Gender::Male => 1,
            Gender::Female => 2,
            Gender::Unknown => 3,
            Gender::Secret => 4,
        }
    }
}

/// Height and weight go in the user's unit system; the facts do not state the units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UserProfile {
    pub gender: Gender,
    pub height: u32,
    pub weight: f32,
    pub age_years: u32,
}

/// The facts do not state the units of the distance and calorie goals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Goals {
    pub steps: u32,
    pub distance: u32,
    pub calories: u32,
    pub active_seconds: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateLimits {
    pub max_bpm: u32,
    pub min_bpm: u32,
}

/// AES: gender, height, weight and age for the watch's calorie and distance estimates.
pub fn set_user_profile(profile: &UserProfile) -> Request {
    let mut value = Vec::new();
    encode_varint_field(GENDER_FIELD, profile.gender.code(), &mut value);
    encode_varint_field(HEIGHT_FIELD, u64::from(profile.height), &mut value);
    encode_fixed32_field(WEIGHT_FIELD, profile.weight.to_bits(), &mut value);
    encode_varint_field(AGE_FIELD, u64::from(profile.age_years), &mut value);
    set_property(USER_PROFILE, &value)
}

/// AES: daily goals, always enabled as the vendor app sends them.
pub fn set_goals(goals: &Goals) -> Request {
    let mut value = Vec::new();
    encode_varint_field(ENABLE_FIELD, ENABLED, &mut value);
    encode_varint_field(GOAL_STEP_FIELD, u64::from(goals.steps), &mut value);
    encode_varint_field(GOAL_DISTANCE_FIELD, u64::from(goals.distance), &mut value);
    encode_varint_field(GOAL_CALORIES_FIELD, u64::from(goals.calories), &mut value);
    encode_varint_field(
        GOAL_DURATION_FIELD,
        u64::from(goals.active_seconds),
        &mut value,
    );
    set_property(HEALTH_SETTING_GOAL, &value)
}

/// AES: alerts outside the limits.
pub fn enable_heart_rate_alert(limits: HeartRateLimits) -> Request {
    heart_rate_alert(ENABLED, limits)
}

/// AES: the vendor app still sends the limits.
pub fn disable_heart_rate_alert(limits: HeartRateLimits) -> Request {
    heart_rate_alert(DISABLED, limits)
}

fn heart_rate_alert(enable: u64, limits: HeartRateLimits) -> Request {
    let mut value = Vec::new();
    encode_varint_field(ENABLE_FIELD, enable, &mut value);
    encode_varint_field(HEART_RATE_MAX_FIELD, u64::from(limits.max_bpm), &mut value);
    encode_varint_field(HEART_RATE_MIN_FIELD, u64::from(limits.min_bpm), &mut value);
    set_property(HEALTH_SETTING_AUTO_HEART_RATE, &value)
}

/// AES: all-day stress measurement on.
pub fn enable_auto_stress() -> Request {
    auto_stress(ENABLED)
}

pub fn disable_auto_stress() -> Request {
    auto_stress(DISABLED)
}

fn auto_stress(enable: u64) -> Request {
    let mut value = Vec::new();
    encode_varint_field(ENABLE_FIELD, enable, &mut value);
    set_property(HEALTH_SETTING_AUTO_STRESS, &value)
}

/// AES, after every connect: subscribes to health and sport pushes, repeated unpacked as proto2 does by default.
pub fn monitor_real_time_data() -> Request {
    let mut value = Vec::new();
    encode_varint_field(MONITOR_DATA_TYPE_FIELD, HEALTH_ACTIVITIES, &mut value);
    encode_varint_field(MONITOR_DATA_TYPE_FIELD, SPORT_RECORD, &mut value);
    set_property(MONITOR_REAL_TIME_DATA, &value)
}

fn set_property(id: u64, value: &[u8]) -> Request {
    let mut body = Vec::new();
    encode_varint_field(PROP_ID_FIELD, id, &mut body);
    encode_bytes_field(PROP_VALUE_FIELD, value, &mut body);
    Request {
        cmd: Cmd::PROP_SET,
        body,
    }
}

/// AES: PROP_GET of the battery property.
pub fn read_battery() -> Request {
    let mut body = Vec::new();
    encode_varint_field(PROP_GET_IDS_FIELD, DEVICE_PROPERTY_BATTERY, &mut body);
    Request {
        cmd: Cmd::PROP_GET,
        body,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastCharge {
    pub at: UnixSeconds,
    pub zone: TimeZone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub last_charge: Option<LastCharge>,
}

/// The battery is the first value of the PROP_GET result.
pub fn decode_battery_result(value: &[u8]) -> Result<Battery, Error> {
    let fields = decode_fields(value)?;
    let battery = find_all_bytes(&fields, PROP_GET_VALUES_FIELD)
        .into_iter()
        .next()
        .ok_or(Error::MissingField { field: "prop_val" })?;
    decode_battery(battery)
}

/// A property the watch publishes on its own; only the battery is documented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishedProperty {
    Battery(Battery),
    NotDecoded { id: u64 },
}

/// The value of a PROP_PUBLISH request; answer it with `success_response` first.
pub fn decode_property_publish(value: &[u8]) -> Result<PublishedProperty, Error> {
    let fields = decode_fields(value)?;
    match find_varint(&fields, PROP_ID_FIELD).unwrap_or(0) {
        DEVICE_PROPERTY_BATTERY => {
            decode_battery(find_bytes(&fields, PROP_VALUE_FIELD).unwrap_or_default())
                .map(PublishedProperty::Battery)
        }
        id => Ok(PublishedProperty::NotDecoded { id }),
    }
}

fn decode_battery(value: &[u8]) -> Result<Battery, Error> {
    let fields = decode_fields(value)?;
    let last_charge = find_bytes(&fields, LAST_CHARGE_TIME_FIELD)
        .map(decode_last_charge)
        .transpose()?;
    Ok(Battery {
        percent: number(&fields, BATTERY_FIELD, "battery")?,
        last_charge,
    })
}

fn decode_last_charge(bytes: &[u8]) -> Result<LastCharge, Error> {
    let fields = decode_fields(bytes)?;
    Ok(LastCharge {
        at: UnixSeconds(number(&fields, LOCAL_TIMESTAMP_FIELD, "timestamp")?),
        zone: decode_time_zone(find_bytes(&fields, LOCAL_TIME_ZONE_FIELD).unwrap_or_default())?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BATTERY: &str = "0855121c08a89caed80612140a0c417369612f4b6f6c6b61746110b0b5021800";
    const LIMITS: HeartRateLimits = HeartRateLimits {
        max_bpm: 160,
        min_bpm: 50,
    };

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn battery_charged_at_eight_in_india() -> Battery {
        Battery {
            percent: 85,
            last_charge: Some(LastCharge {
                at: UnixSeconds(1_795_919_400),
                zone: TimeZone {
                    id: "Asia/Kolkata".to_string(),
                    offset_seconds: 19_800,
                    dst_savings_seconds: 0,
                },
            }),
        }
    }

    fn prop_set(body: &str) -> Request {
        Request {
            cmd: Cmd::PROP_SET,
            body: hex(body),
        }
    }

    #[test]
    fn sets_the_user_profile_with_a_float_weight() {
        let profile = UserProfile {
            gender: Gender::Male,
            height: 175,
            weight: 70.5,
            age_years: 30,
        };

        assert_eq!(
            set_user_profile(&profile),
            prop_set("0801120c080110af011d00008d42281e")
        );
    }

    #[test]
    fn sets_enabled_goals() {
        let goals = Goals {
            steps: 8_000,
            distance: 5_000,
            calories: 300,
            active_seconds: 1_800,
        };

        assert_eq!(
            set_goals(&goals),
            prop_set("08cb01120e080110c03e18882720ac0228880e")
        );
    }

    #[test]
    fn enables_the_heart_rate_alert_with_its_limits() {
        assert_eq!(
            enable_heart_rate_alert(LIMITS),
            prop_set("08c9011207080118a0012032")
        );
    }

    #[test]
    fn disables_the_heart_rate_alert_keeping_its_limits() {
        assert_eq!(
            disable_heart_rate_alert(LIMITS),
            prop_set("08c9011207080018a0012032")
        );
    }

    #[test]
    fn switches_auto_stress_on_and_off() {
        assert_eq!(
            (enable_auto_stress(), disable_auto_stress()),
            (prop_set("08cf0112020801"), prop_set("08cf0112020800"))
        );
    }

    #[test]
    fn subscribes_to_health_and_sport_pushes() {
        assert_eq!(monitor_real_time_data(), prop_set("08c801120408010802"));
    }

    #[test]
    fn reads_the_battery_property() {
        assert_eq!(
            read_battery(),
            Request {
                cmd: Cmd::PROP_GET,
                body: hex("089003"),
            }
        );
    }

    #[test]
    fn maps_every_gender() {
        let codes: Vec<u64> = [
            Gender::Male,
            Gender::Female,
            Gender::Unknown,
            Gender::Secret,
        ]
        .into_iter()
        .map(Gender::code)
        .collect();

        assert_eq!(codes, vec![1, 2, 3, 4]);
    }

    #[test]
    fn decodes_the_battery_and_its_last_charge() {
        let result = [&[0x0A, 0x20][..], &hex(BATTERY)].concat();

        assert_eq!(
            decode_battery_result(&result),
            Ok(battery_charged_at_eight_in_india())
        );
    }

    #[test]
    fn decodes_a_battery_without_a_last_charge() {
        assert_eq!(
            decode_battery_result(&hex("0a020855")),
            Ok(Battery {
                percent: 85,
                last_charge: None,
            })
        );
    }

    #[test]
    fn rejects_a_battery_result_without_a_value() {
        assert_eq!(
            decode_battery_result(&[]),
            Err(Error::MissingField { field: "prop_val" })
        );
    }

    #[test]
    fn rejects_a_battery_level_beyond_a_byte() {
        assert_eq!(
            decode_battery_result(&hex("0a0308ac02")),
            Err(Error::ValueOutOfRange {
                field: "battery",
                value: 300
            })
        );
    }

    #[test]
    fn decodes_a_published_battery() {
        let publish = [&hex("08900312"), &[0x20][..], &hex(BATTERY)].concat();

        assert_eq!(
            decode_property_publish(&publish),
            Ok(PublishedProperty::Battery(
                battery_charged_at_eight_in_india()
            ))
        );
    }

    #[test]
    fn leaves_other_published_properties_undecoded() {
        assert_eq!(
            decode_property_publish(&hex("08641200")),
            Ok(PublishedProperty::NotDecoded { id: 100 })
        );
    }
}
