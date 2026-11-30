use super::message::flag;
use super::{Channel, Cmd, Error, Request};
use crate::protobuf::{
    Field, decode_fields, encode_bytes_field, encode_fixed32_field, encode_varint_field,
    find_all_bytes, find_bytes, find_varint,
};
use crate::ryeex_family::{int32, number, text};

const PROP_IDS_FIELD: u32 = 1;
const PROP_VALUES_FIELD: u32 = 1;
const PROP_ID_FIELD: u32 = 1;
const PROP_VALUE_FIELD: u32 = 2;
const VALUE_FIELD: u32 = 1;
const UNIT_FIELD: u32 = 2;
const LAST_TIME_FIELD: u32 = 2;
const LAST_MAX_FIELD: u32 = 3;
const LAST_MIN_FIELD: u32 = 4;
const ENABLE_FIELD: u32 = 1;
const INTERVAL_FIELD: u32 = 2;
const ALERT_MAX_FIELD: u32 = 3;
const ALERT_MIN_FIELD: u32 = 4;
const TIME_ZONE_FIELD: u32 = 3;
const AUTO_LOCATION_FIELD: u32 = 1;
const CITY_FIELD: u32 = 2;
const ZONE_OFFSET_FIELD: u32 = 3;
const SPORT_PEDO_CURRENT_STEPS: u64 = 0;
const HEALTH_LAST_HEART_RATE: u64 = 1000;
const HEALTH_SETTING_HEART_RATE_AUTO: u64 = 1001;
const HEALTH_TARGET_STEP: u64 = 1004;
const HEALTH_CURRENT_CALORIES: u64 = 1007;
const HEALTH_CURRENT_DISTANCE: u64 = 1008;
const HEALTH_TARGET_CALORIES: u64 = 1010;
const HEALTH_LAST_BLOOD_OXYGEN: u64 = 1012;
const HEALTH_LAST_BODY_TEMPERATURE: u64 = 1017;
const HEALTH_TARGET_DISTANCE: u64 = 1020;
const HEALTH_SETTING_STRESS_AUTO: u64 = 1021;
const DEVICE_REMAINING_POWER: u64 = 2001;
const PERSONAL_GENDER: u64 = 4001;
const PERSONAL_HEIGHT: u64 = 4003;
const PERSONAL_WEIGHT: u64 = 4004;
const APP_USER_CONFIG: u64 = 6000;
const DEVICE_HOUR_SHOW_TYPE: u64 = 8002;
const ACTIVITY_SNAPSHOT: [u64; 7] = [
    SPORT_PEDO_CURRENT_STEPS,
    HEALTH_CURRENT_CALORIES,
    HEALTH_CURRENT_DISTANCE,
    HEALTH_LAST_HEART_RATE,
    HEALTH_LAST_BLOOD_OXYGEN,
    DEVICE_REMAINING_POWER,
    HEALTH_LAST_BODY_TEMPERATURE,
];
const CENTIMETRES: u64 = 0;
const KILOGRAMS: u64 = 0;
const ENABLED: u64 = 1;
const DISABLED: u64 = 0;
const AUTO_LOCATION_ENABLED: u64 = 1;
pub(super) const BODY_TEMPERATURE_BASE_DECI_CELSIUS: i32 = 350;

/// RC4: PROP_GET of the battery.
pub fn read_battery() -> Request {
    read_properties(&[DEVICE_REMAINING_POWER])
}

/// `last_time` is optional and its unit not stated; 0 when absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub last_time: i32,
}

pub fn decode_battery_result(value: &[u8]) -> Result<Battery, Error> {
    let [battery] = property_values(value)?;
    decode_battery(&battery)
}

/// RC4: PROP_GET of the heart-rate alert.
pub fn read_heart_rate_alert() -> Request {
    read_properties(&[HEALTH_SETTING_HEART_RATE_AUTO])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateLimits {
    pub max_bpm: u32,
    pub min_bpm: u32,
}

/// NoiseFit leaves the interval 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateAlert {
    pub enabled: bool,
    pub interval_seconds: u32,
    pub limits: HeartRateLimits,
}

pub fn decode_heart_rate_alert_result(value: &[u8]) -> Result<HeartRateAlert, Error> {
    let [alert] = property_values(value)?;
    let fields = decode_fields(&alert)?;
    Ok(HeartRateAlert {
        enabled: flag(&fields, ENABLE_FIELD),
        interval_seconds: number(&fields, INTERVAL_FIELD, "interval")?,
        limits: HeartRateLimits {
            max_bpm: number(&fields, ALERT_MAX_FIELD, "max")?,
            min_bpm: number(&fields, ALERT_MIN_FIELD, "min")?,
        },
    })
}

/// RC4, at login: the configuration that picks the zone for the time push.
pub fn read_user_config() -> Request {
    read_properties(&[APP_USER_CONFIG])
}

/// Automatic means the phone's zone; otherwise `city` is a Java zone id. `offset`'s unit is not stated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredTimeZone {
    pub automatic: bool,
    pub city: String,
    pub offset: i32,
}

/// Without a time zone the vendor app uses the phone's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserConfig {
    pub time_zone: Option<ConfiguredTimeZone>,
}

pub fn decode_user_config_result(value: &[u8]) -> Result<UserConfig, Error> {
    let [config] = property_values(value)?;
    let fields = decode_fields(&config)?;
    let time_zone = find_bytes(&fields, TIME_ZONE_FIELD)
        .map(decode_configured_time_zone)
        .transpose()?;
    Ok(UserConfig { time_zone })
}

fn decode_configured_time_zone(bytes: &[u8]) -> Result<ConfiguredTimeZone, Error> {
    let fields = decode_fields(bytes)?;
    Ok(ConfiguredTimeZone {
        automatic: find_varint(&fields, AUTO_LOCATION_FIELD) == Some(AUTO_LOCATION_ENABLED),
        city: text(&fields, CITY_FIELD),
        offset: int32(&fields, ZONE_OFFSET_FIELD, "offset")?,
    })
}

/// RC4: current totals and latest measurements; NoiseFit never asks for them.
pub fn read_activity_snapshot() -> Request {
    read_properties(&ACTIVITY_SNAPSHOT)
}

/// The latest measurement the watch keeps; the unit of `time` is not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastReading {
    pub value: i32,
    pub time: i64,
    pub max: i32,
    pub min: i32,
}

/// Raw values, each `raw / 10 + 35` °C; whether body or skin is not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyTemperature(pub LastReading);

impl BodyTemperature {
    /// The latest value in tenths of a degree Celsius.
    pub fn deci_celsius(&self) -> i32 {
        self.0.value + BODY_TEMPERATURE_BASE_DECI_CELSIUS
    }
}

/// Calories and distance are passed on unconverted, their units not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivitySnapshot {
    pub steps: u32,
    pub calories: u32,
    pub distance: u32,
    pub heart_rate_bpm: LastReading,
    pub blood_oxygen_percent: LastReading,
    pub battery_percent: u8,
    pub body_temperature: BodyTemperature,
}

pub fn decode_activity_snapshot(value: &[u8]) -> Result<ActivitySnapshot, Error> {
    let [
        steps,
        calories,
        distance,
        heart_rate,
        blood_oxygen,
        battery,
        temperature,
    ] = property_values(value)?;
    Ok(ActivitySnapshot {
        steps: single_value(&steps, "steps")?,
        calories: single_value(&calories, "cal")?,
        distance: single_value(&distance, "dis")?,
        heart_rate_bpm: decode_last_reading(&heart_rate)?,
        blood_oxygen_percent: decode_last_reading(&blood_oxygen)?,
        battery_percent: decode_battery(&battery)?.percent,
        body_temperature: BodyTemperature(decode_last_reading(&temperature)?),
    })
}

fn read_properties(ids: &[u64]) -> Request {
    let mut body = Vec::new();
    for &id in ids {
        encode_varint_field(PROP_IDS_FIELD, id, &mut body);
    }
    Request {
        cmd: Cmd::PROP_GET,
        channel: Channel::Rc4,
        body,
    }
}

/// One value per requested id, in request order; fewer than asked for is an error.
fn property_values<const COUNT: usize>(value: &[u8]) -> Result<[Vec<u8>; COUNT], Error> {
    let fields = decode_fields(value)?;
    let values = find_all_bytes(&fields, PROP_VALUES_FIELD);
    let asked_for: [&[u8]; COUNT] = values
        .get(..COUNT)
        .and_then(|first| first.try_into().ok())
        .ok_or(Error::PropertyCount {
            expected: COUNT,
            actual: values.len(),
        })?;
    Ok(asked_for.map(<[u8]>::to_vec))
}

fn decode_battery(bytes: &[u8]) -> Result<Battery, Error> {
    let fields = decode_fields(bytes)?;
    Ok(Battery {
        percent: number(&fields, VALUE_FIELD, "power")?,
        last_time: int32(&fields, LAST_TIME_FIELD, "lastTime")?,
    })
}

fn single_value(bytes: &[u8], name: &'static str) -> Result<u32, Error> {
    Ok(number(&decode_fields(bytes)?, VALUE_FIELD, name)?)
}

fn decode_last_reading(bytes: &[u8]) -> Result<LastReading, Error> {
    let fields = decode_fields(bytes)?;
    Ok(LastReading {
        value: int32(&fields, VALUE_FIELD, "value")?,
        time: int64(&fields, LAST_TIME_FIELD),
        max: int32(&fields, LAST_MAX_FIELD, "max")?,
        min: int32(&fields, LAST_MIN_FIELD, "min")?,
    })
}

fn int64(fields: &[Field<'_>], field_number: u32) -> i64 {
    find_varint(fields, field_number).unwrap_or(0) as i64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gender {
    Female,
    /// NoiseFit sends it for every choice but female.
    Male,
}

impl Gender {
    fn code(self) -> u64 {
        match self {
            Gender::Female => 0,
            Gender::Male => 1,
        }
    }
}

/// RC4: the user's gender.
pub fn set_gender(gender: Gender) -> Request {
    set_property(PERSONAL_GENDER, &value_message(gender.code()))
}

/// RC4: the user's height in centimetres.
pub fn set_height(centimetres: f32) -> Request {
    set_property(PERSONAL_HEIGHT, &measure(centimetres, CENTIMETRES))
}

/// RC4: the user's weight in kilograms.
pub fn set_weight(kilograms: f32) -> Request {
    set_property(PERSONAL_WEIGHT, &measure(kilograms, KILOGRAMS))
}

/// RC4: the daily step goal.
pub fn set_step_goal(steps: u32) -> Request {
    set_property(HEALTH_TARGET_STEP, &value_message(u64::from(steps)))
}

/// RC4: the daily calorie goal, as the app holds it; the unit is not stated.
pub fn set_calorie_goal(calories: u32) -> Request {
    set_property(HEALTH_TARGET_CALORIES, &value_message(u64::from(calories)))
}

/// RC4: the daily distance goal, as the app holds it; the unit is not stated.
pub fn set_distance_goal(distance: u32) -> Request {
    set_property(HEALTH_TARGET_DISTANCE, &value_message(u64::from(distance)))
}

/// RC4: alerts outside the limits; `interval_seconds` is whole minutes in seconds, 0 in NoiseFit.
pub fn enable_heart_rate_alert(interval_seconds: u32, limits: HeartRateLimits) -> Request {
    heart_rate_alert(ENABLED, interval_seconds, limits)
}

/// RC4: the vendor app still sends the interval and limits.
pub fn disable_heart_rate_alert(interval_seconds: u32, limits: HeartRateLimits) -> Request {
    heart_rate_alert(DISABLED, interval_seconds, limits)
}

fn heart_rate_alert(enable: u64, interval_seconds: u32, limits: HeartRateLimits) -> Request {
    let mut value = Vec::new();
    encode_varint_field(ENABLE_FIELD, enable, &mut value);
    encode_varint_field(INTERVAL_FIELD, u64::from(interval_seconds), &mut value);
    encode_varint_field(ALERT_MAX_FIELD, u64::from(limits.max_bpm), &mut value);
    encode_varint_field(ALERT_MIN_FIELD, u64::from(limits.min_bpm), &mut value);
    set_property(HEALTH_SETTING_HEART_RATE_AUTO, &value)
}

/// RC4: all-day stress on, without the interval NoiseFit never sets.
pub fn enable_auto_stress() -> Request {
    set_property(HEALTH_SETTING_STRESS_AUTO, &value_message(ENABLED))
}

pub fn disable_auto_stress() -> Request {
    set_property(HEALTH_SETTING_STRESS_AUTO, &value_message(DISABLED))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HourFormat {
    Hour12,
    Hour24,
}

impl HourFormat {
    fn code(self) -> u64 {
        match self {
            HourFormat::Hour12 => 0,
            HourFormat::Hour24 => 1,
        }
    }
}

/// RC4, before each time push.
pub fn set_hour_format(format: HourFormat) -> Request {
    set_property(DEVICE_HOUR_SHOW_TYPE, &value_message(format.code()))
}

fn value_message(value: u64) -> Vec<u8> {
    let mut message = Vec::new();
    encode_varint_field(VALUE_FIELD, value, &mut message);
    message
}

fn measure(amount: f32, unit: u64) -> Vec<u8> {
    let mut message = Vec::new();
    encode_fixed32_field(VALUE_FIELD, amount.to_bits(), &mut message);
    encode_varint_field(UNIT_FIELD, unit, &mut message);
    message
}

fn set_property(id: u64, value: &[u8]) -> Request {
    let mut body = Vec::new();
    encode_varint_field(PROP_ID_FIELD, id, &mut body);
    encode_bytes_field(PROP_VALUE_FIELD, value, &mut body);
    Request {
        cmd: Cmd::PROP_SET,
        channel: Channel::Rc4,
        body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: &str = concat!(
        "0a0308f02e0a040890a10f0a0308e8200a0c084810a89caed806187820370a0c086110a89caed8061863",
        "205e0a0208550a15080e10a89caed806181020feffffffffffffffff01"
    );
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

    fn prop_get(body: &str) -> Request {
        Request {
            cmd: Cmd::PROP_GET,
            channel: Channel::Rc4,
            body: hex(body),
        }
    }

    fn prop_set(body: &str) -> Request {
        Request {
            cmd: Cmd::PROP_SET,
            channel: Channel::Rc4,
            body: hex(body),
        }
    }

    fn reading(value: i32, max: i32, min: i32) -> LastReading {
        LastReading {
            value,
            time: 1_795_919_400,
            max,
            min,
        }
    }

    #[test]
    fn reads_the_battery_property() {
        assert_eq!(read_battery(), prop_get("08d10f"));
    }

    #[test]
    fn decodes_the_battery_and_its_last_time() {
        assert_eq!(
            decode_battery_result(&hex("0a08085510a89caed806")),
            Ok(Battery {
                percent: 85,
                last_time: 1_795_919_400,
            })
        );
    }

    #[test]
    fn rejects_a_result_without_the_value_asked_for() {
        assert_eq!(
            decode_battery_result(&[]),
            Err(Error::PropertyCount {
                expected: 1,
                actual: 0
            })
        );
    }

    #[test]
    fn reads_the_heart_rate_alert_property() {
        assert_eq!(read_heart_rate_alert(), prop_get("08e907"));
    }

    #[test]
    fn decodes_the_heart_rate_alert() {
        assert_eq!(
            decode_heart_rate_alert_result(&hex("0a0a080110d80418a0012032")),
            Ok(HeartRateAlert {
                enabled: true,
                interval_seconds: 600,
                limits: LIMITS,
            })
        );
    }

    #[test]
    fn reads_the_user_config_property() {
        assert_eq!(read_user_config(), prop_get("08f02e"));
    }

    #[test]
    fn decodes_a_configured_city_zone() {
        assert_eq!(
            decode_user_config_result(&hex("0a151a130800120c417369612f4b6f6c6b61746118ca02")),
            Ok(UserConfig {
                time_zone: Some(ConfiguredTimeZone {
                    automatic: false,
                    city: "Asia/Kolkata".to_string(),
                    offset: 330,
                }),
            })
        );
    }

    #[test]
    fn reads_auto_location_1_as_automatic() {
        let config = decode_user_config_result(&hex("0a041a020801")).unwrap();

        assert_eq!(config.time_zone.map(|zone| zone.automatic), Some(true));
    }

    #[test]
    fn reads_a_config_without_a_zone() {
        assert_eq!(
            decode_user_config_result(&hex("0a00")),
            Ok(UserConfig { time_zone: None })
        );
    }

    #[test]
    fn reads_the_snapshot_ids_in_the_documented_order() {
        assert_eq!(
            read_activity_snapshot(),
            prop_get("080008ef0708f00708e80708f40708d10f08f907")
        );
    }

    #[test]
    fn decodes_the_activity_snapshot() {
        assert_eq!(
            decode_activity_snapshot(&hex(SNAPSHOT)),
            Ok(ActivitySnapshot {
                steps: 6_000,
                calories: 250_000,
                distance: 4_200,
                heart_rate_bpm: reading(72, 120, 55),
                blood_oxygen_percent: reading(97, 99, 94),
                battery_percent: 85,
                body_temperature: BodyTemperature(reading(14, 16, -2)),
            })
        );
    }

    #[test]
    fn rejects_a_snapshot_with_fewer_values_than_ids() {
        assert_eq!(
            decode_activity_snapshot(&hex("0a0308f02e")),
            Err(Error::PropertyCount {
                expected: 7,
                actual: 1
            })
        );
    }

    #[test]
    fn scales_the_body_temperature_to_tenths_of_a_degree() {
        assert_eq!(BodyTemperature(reading(14, 0, 0)).deci_celsius(), 364);
    }

    #[test]
    fn sets_the_female_gender_as_0() {
        assert_eq!(set_gender(Gender::Female), prop_set("08a11f12020800"));
    }

    #[test]
    fn sets_the_male_gender_as_1() {
        assert_eq!(set_gender(Gender::Male), prop_set("08a11f12020801"));
    }

    #[test]
    fn sets_the_height_as_a_float_in_centimetres() {
        assert_eq!(set_height(175.5), prop_set("08a31f12070d00802f431000"));
    }

    #[test]
    fn sets_the_weight_as_a_float_in_kilograms() {
        assert_eq!(set_weight(70.25), prop_set("08a41f12070d00808c421000"));
    }

    #[test]
    fn sets_the_step_goal() {
        assert_eq!(set_step_goal(8_000), prop_set("08ec07120308c03e"));
    }

    #[test]
    fn sets_the_calorie_goal() {
        assert_eq!(set_calorie_goal(300), prop_set("08f207120308ac02"));
    }

    #[test]
    fn sets_the_distance_goal() {
        assert_eq!(set_distance_goal(5_000), prop_set("08fc071203088827"));
    }

    #[test]
    fn enables_the_heart_rate_alert_with_a_zero_interval() {
        assert_eq!(
            enable_heart_rate_alert(0, LIMITS),
            prop_set("08e90712090801100018a0012032")
        );
    }

    #[test]
    fn disables_the_heart_rate_alert_with_its_limits() {
        assert_eq!(
            disable_heart_rate_alert(600, LIMITS),
            prop_set("08e907120a080010d80418a0012032")
        );
    }

    #[test]
    fn enables_auto_stress_without_an_interval() {
        assert_eq!(enable_auto_stress(), prop_set("08fd0712020801"));
    }

    #[test]
    fn disables_auto_stress() {
        assert_eq!(disable_auto_stress(), prop_set("08fd0712020800"));
    }

    #[test]
    fn sets_the_12_hour_clock_as_0() {
        assert_eq!(
            set_hour_format(HourFormat::Hour12),
            prop_set("08c23e12020800")
        );
    }

    #[test]
    fn sets_the_24_hour_clock_as_1() {
        assert_eq!(
            set_hour_format(HourFormat::Hour24),
            prop_set("08c23e12020801")
        );
    }
}
