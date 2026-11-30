use super::fields::{require_length, u16_be, u32_be};
use super::{Error, encode_frame};
use crate::time::{UnixSeconds, UtcOffset};

const SET_TIME: u8 = 0x10;
const GET_REALTIME_ACTIVITY: u8 = 0x11;
const GET_BATTERY: u8 = 0x12;
pub(super) const LIVE_HEART_RATE: u8 = 0x13;
const HEART_RATE_SWITCH: u8 = 0x14;
const GET_DEVICE_INFO: u8 = 0x18;
const SET_PHONE_OS: u8 = 0x20;
const GET_BAND_INFO: u8 = 0x21;
const SET_USER_INFO: u8 = 0x22;
const GET_SLEEP_TOKEN: u8 = 0x30;
const GET_HEALTH_SUMMARY: u8 = 0x37;
const QUERY: u8 = 0x00;
const ANDROID: u8 = 0x00;
const SECONDS_PER_MINUTE: i64 = 60;
const LOWEST_BATTERY_LEVEL: u8 = 1;
const FULL_BATTERY_LEVEL: u8 = 100;
const NO_HEART_RATE: u8 = 0;
const ACTIVITY_LENGTH: usize = 12;
const SUMMARY_LENGTH: usize = 13;
const SUMMARY_WITH_TOTALS_LENGTH: usize = 21;
const SEND_TIME_AGAIN_STATUSES: [u8; 2] = [1, 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HourFormat {
    TwentyFourHour = 0,
    TwelveHour = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sex {
    Female = 0,
    Male = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserProfile {
    pub height_centimetres: u8,
    pub weight_kilograms: u8,
    pub sex: Sex,
    pub age_years: u8,
}

/// Today's running totals; calories are small calories, 1000 to the kcal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub steps: u32,
    pub calories: u32,
    pub distance_metres: u32,
}

/// The watch's answer to a clock frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeAck {
    Accepted,
    /// Status 1 or 2, whose meaning the facts leave open; the vendor app sends the clock again.
    SendAgain,
}

/// Today's summary from C16_T watches; distance and calories come only in longer replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthSummary {
    pub step_goal: u32,
    pub steps: u32,
    pub heart_rate: Option<u8>,
    pub spo2_percent: u8,
    pub sleep_minutes: u16,
    pub sleep_quality: u8,
    pub distance_centimetres: Option<u32>,
    pub calories: Option<u32>,
}

/// Tells the watch the phone runs Android; its reply starts the sync.
pub fn set_phone_os_command() -> Vec<u8> {
    query(SET_PHONE_OS, ANDROID)
}

pub fn device_info_request() -> Vec<u8> {
    query(GET_DEVICE_INFO, QUERY)
}

pub fn battery_request() -> Vec<u8> {
    query(GET_BATTERY, QUERY)
}

/// Opens every vendor sync; no parser reads the 0x21 reply, so its content is unknown.
pub fn band_info_request() -> Vec<u8> {
    query(GET_BAND_INFO, QUERY)
}

/// Sent in every vendor sync; only the legacy type-1 parser reads the reply.
pub fn sleep_token_request() -> Vec<u8> {
    query(GET_SLEEP_TOKEN, QUERY)
}

/// While on, the watch sends a live heart-rate frame for each reading.
pub fn heart_rate_switch_request(enabled: bool) -> Vec<u8> {
    query(HEART_RATE_SWITCH, u8::from(enabled))
}

pub fn realtime_activity_request() -> Vec<u8> {
    query(GET_REALTIME_ACTIVITY, QUERY)
}

/// Only C16_T watches (device type 10) answer this; the others sync history instead.
pub fn health_summary_request() -> Vec<u8> {
    query(GET_HEALTH_SUMMARY, QUERY)
}

fn query(command: u8, argument: u8) -> Vec<u8> {
    encode_frame(command, &[argument]).expect("a one-byte payload always fits a frame")
}

/// C16 and N02 watches (device types 8 and 9) keep their clock in UTC.
pub fn set_utc_time_command(
    format: HourFormat,
    now: UnixSeconds,
    time_zone_id: &str,
) -> Result<Vec<u8>, Error> {
    set_time_command(format, now.0, time_zone_id)
}

/// C16_T watches (device type 10) keep local time: UTC seconds plus the zone's standard offset.
pub fn set_local_time_command(
    format: HourFormat,
    now: UnixSeconds,
    standard_offset: UtcOffset,
    time_zone_id: &str,
) -> Result<Vec<u8>, Error> {
    let local = i64::from(now.0) + i64::from(standard_offset.minutes) * SECONDS_PER_MINUTE;
    let local = u32::try_from(local).map_err(|_| Error::TimeOutOfRange)?;
    set_time_command(format, local, time_zone_id)
}

/// `[hour format][seconds u32 LE][time-zone id in ASCII]`, e.g. `Asia/Kolkata`.
fn set_time_command(
    format: HourFormat,
    seconds: u32,
    time_zone_id: &str,
) -> Result<Vec<u8>, Error> {
    if !time_zone_id.is_ascii() {
        return Err(Error::TimeZoneNotAscii);
    }
    let mut payload = vec![format as u8];
    payload.extend_from_slice(&seconds.to_le_bytes());
    payload.extend_from_slice(time_zone_id.as_bytes());
    encode_frame(SET_TIME, &payload)
}

pub fn set_user_info_command(profile: UserProfile) -> Vec<u8> {
    let payload = [
        profile.height_centimetres,
        profile.weight_kilograms,
        profile.sex as u8,
        profile.age_years,
    ];
    encode_frame(SET_USER_INFO, &payload).expect("a four-byte payload always fits a frame")
}

pub fn decode_time_ack(payload: &[u8]) -> Result<TimeAck, Error> {
    require_length(payload, 1)?;
    if SEND_TIME_AGAIN_STATUSES.contains(&payload[0]) {
        return Ok(TimeAck::SendAgain);
    }
    Ok(TimeAck::Accepted)
}

/// Battery percent; the app ignores levels outside 1 to 100.
pub fn decode_battery(payload: &[u8]) -> Result<Option<u8>, Error> {
    require_length(payload, 1)?;
    let level = payload[0];
    Ok((LOWEST_BATTERY_LEVEL..=FULL_BATTERY_LEVEL)
        .contains(&level)
        .then_some(level))
}

/// The heart rate measured now, sent while live measuring is on; 0 means no reading yet.
pub fn decode_live_heart_rate(payload: &[u8]) -> Result<Option<u8>, Error> {
    require_length(payload, 1)?;
    Ok((payload[0] != NO_HEART_RATE).then_some(payload[0]))
}

pub fn decode_realtime_activity(payload: &[u8]) -> Result<Activity, Error> {
    require_length(payload, ACTIVITY_LENGTH)?;
    Ok(Activity {
        steps: u32_be(payload, 0),
        calories: u32_be(payload, 4),
        distance_metres: u32_be(payload, 8),
    })
}

pub fn decode_health_summary(payload: &[u8]) -> Result<HealthSummary, Error> {
    require_length(payload, SUMMARY_LENGTH)?;
    let has_totals = payload.len() >= SUMMARY_WITH_TOTALS_LENGTH;
    Ok(HealthSummary {
        step_goal: u32_be(payload, 0),
        steps: u32_be(payload, 4),
        heart_rate: (payload[8] != NO_HEART_RATE).then_some(payload[8]),
        spo2_percent: payload[9],
        sleep_minutes: u16_be(payload, 10),
        sleep_quality: payload[12],
        distance_centimetres: has_totals.then(|| u32_be(payload, 13)),
        calories: has_totals.then(|| u32_be(payload, 17)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_08_00_UTC: UnixSeconds = UnixSeconds(1_795_939_200);

    #[test]
    fn builds_the_documented_queries() {
        let queries = vec![
            set_phone_os_command(),
            device_info_request(),
            battery_request(),
            realtime_activity_request(),
            health_summary_request(),
            band_info_request(),
            sleep_token_request(),
        ];

        assert_eq!(
            queries,
            vec![
                vec![0x00, 0x02, 0x20, 0x00, 0xBD, 0x31],
                vec![0x00, 0x02, 0x18, 0x00, 0x56, 0x18],
                vec![0x00, 0x02, 0x12, 0x00, 0xBF, 0x37],
                vec![0x00, 0x02, 0x11, 0x00, 0xE3, 0xC2],
                vec![0x00, 0x02, 0x37, 0x00, 0x16, 0xE8],
                vec![0x00, 0x02, 0x21, 0x00, 0x89, 0x62],
                vec![0x00, 0x02, 0x30, 0x00, 0x9B, 0x51],
            ]
        );
    }

    #[test]
    fn sets_utc_time_little_endian_with_the_zone_id() {
        assert_eq!(
            set_utc_time_command(HourFormat::TwelveHour, NOVEMBER_29_2026_08_00_UTC, "UTC"),
            Ok(vec![
                0x00, 0x09, 0x10, 0x01, 0x80, 0xDB, 0x0B, 0x6B, 0x55, 0x54, 0x43, 0x7E, 0x76
            ])
        );
    }

    #[test]
    fn adds_the_standard_offset_for_local_time() {
        let india = UtcOffset { minutes: 330 };

        assert_eq!(
            set_local_time_command(
                HourFormat::TwentyFourHour,
                NOVEMBER_29_2026_08_00_UTC,
                india,
                "UTC"
            ),
            Ok(vec![
                0x00, 0x09, 0x10, 0x00, 0xD8, 0x28, 0x0C, 0x6B, 0x55, 0x54, 0x43, 0x00, 0x6C
            ])
        );
    }

    #[test]
    fn rejects_local_time_before_1970() {
        assert_eq!(
            set_local_time_command(
                HourFormat::TwentyFourHour,
                UnixSeconds(0),
                UtcOffset { minutes: -60 },
                "UTC"
            ),
            Err(Error::TimeOutOfRange)
        );
    }

    #[test]
    fn rejects_a_time_zone_id_that_is_not_ascii() {
        assert_eq!(
            set_utc_time_command(HourFormat::TwelveHour, NOVEMBER_29_2026_08_00_UTC, "Zürich"),
            Err(Error::TimeZoneNotAscii)
        );
    }

    #[test]
    fn writes_the_user_profile() {
        let profile = UserProfile {
            height_centimetres: 175,
            weight_kilograms: 60,
            sex: Sex::Male,
            age_years: 25,
        };

        assert_eq!(
            set_user_info_command(profile),
            vec![0x00, 0x05, 0x22, 0xAF, 0x3C, 0x01, 0x19, 0x32, 0x94]
        );
    }

    #[test]
    fn asks_for_the_time_again_only_on_status_1_or_2() {
        assert_eq!(
            [0, 1, 2, 3].map(|status| decode_time_ack(&[status])),
            [
                Ok(TimeAck::Accepted),
                Ok(TimeAck::SendAgain),
                Ok(TimeAck::SendAgain),
                Ok(TimeAck::Accepted)
            ]
        );
    }

    #[test]
    fn rejects_an_empty_time_ack() {
        assert_eq!(
            decode_time_ack(&[]),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    #[test]
    fn decodes_a_full_battery() {
        assert_eq!(decode_battery(&[100]), Ok(Some(100)));
    }

    #[test]
    fn ignores_a_zero_battery_level() {
        assert_eq!(decode_battery(&[0]), Ok(None));
    }

    #[test]
    fn ignores_a_battery_level_above_100() {
        assert_eq!(decode_battery(&[101]), Ok(None));
    }

    #[test]
    fn rejects_an_empty_battery_reply() {
        assert_eq!(
            decode_battery(&[]),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    #[test]
    fn switches_the_heart_rate_measurement_on_and_off() {
        assert_eq!(
            [
                heart_rate_switch_request(true),
                heart_rate_switch_request(false)
            ],
            [
                vec![0x00, 0x02, 0x14, 0x01, 0x16, 0xFC],
                vec![0x00, 0x02, 0x14, 0x00, 0x06, 0xDD]
            ]
        );
    }

    #[test]
    fn decodes_a_live_heart_rate() {
        assert_eq!(decode_live_heart_rate(&[72]), Ok(Some(72)));
    }

    #[test]
    fn reads_a_zero_live_heart_rate_as_no_reading() {
        assert_eq!(decode_live_heart_rate(&[0]), Ok(None));
    }

    #[test]
    fn decodes_realtime_activity_big_endian() {
        let payload = [
            0x00, 0x00, 0x1F, 0x40, 0x00, 0x04, 0x93, 0xE0, 0x00, 0x00, 0x17, 0x70,
        ];

        assert_eq!(
            decode_realtime_activity(&payload),
            Ok(Activity {
                steps: 8_000,
                calories: 300_000,
                distance_metres: 6_000
            })
        );
    }

    #[test]
    fn rejects_a_cut_realtime_activity() {
        assert_eq!(
            decode_realtime_activity(&[0; 11]),
            Err(Error::PayloadTooShort {
                length: 11,
                minimum: 12
            })
        );
    }

    #[test]
    fn decodes_a_health_summary_with_distance_and_calories() {
        let payload = [
            0x00, 0x00, 0x27, 0x10, 0x00, 0x00, 0x1F, 0x40, 72, 97, 0x01, 0xC2, 80, 0x00, 0x09,
            0x27, 0xC0, 0x00, 0x04, 0x93, 0xE0,
        ];

        assert_eq!(
            decode_health_summary(&payload),
            Ok(HealthSummary {
                step_goal: 10_000,
                steps: 8_000,
                heart_rate: Some(72),
                spo2_percent: 97,
                sleep_minutes: 450,
                sleep_quality: 80,
                distance_centimetres: Some(600_000),
                calories: Some(300_000)
            })
        );
    }

    #[test]
    fn leaves_out_totals_and_a_zero_heart_rate_from_a_short_summary() {
        let payload = [
            0x00, 0x00, 0x27, 0x10, 0x00, 0x00, 0x1F, 0x40, 0, 97, 0x01, 0xC2, 80,
        ];

        assert_eq!(
            decode_health_summary(&payload),
            Ok(HealthSummary {
                step_goal: 10_000,
                steps: 8_000,
                heart_rate: None,
                spo2_percent: 97,
                sleep_minutes: 450,
                sleep_quality: 80,
                distance_centimetres: None,
                calories: None
            })
        );
    }

    #[test]
    fn rejects_a_summary_shorter_than_its_fixed_fields() {
        assert_eq!(
            decode_health_summary(&[0; 12]),
            Err(Error::PayloadTooShort {
                length: 12,
                minimum: 13
            })
        );
    }
}
