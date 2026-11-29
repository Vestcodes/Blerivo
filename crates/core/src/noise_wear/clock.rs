use super::{Cmd, Error, Request};
use crate::protobuf::{
    decode_fields, encode_bytes_field, encode_sint32_field, encode_varint_field, find_sint32,
};
use crate::ryeex_family::{number, text};
use crate::time::UnixSeconds;

const PHONE_SYSTEM_FIELD: u32 = 1;
const PLATFORM_FIELD: u32 = 1;
const RUNTIME_CURRENT_TIME_FIELD: u32 = 2;
const CLOCK_CURRENT_TIME_FIELD: u32 = 1;
const TIMESTAMP_FIELD: u32 = 1;
const TIME_FORMAT_FIELD: u32 = 2;
const TIME_ZONE_FIELD: u32 = 3;
const ZONE_ID_FIELD: u32 = 1;
const ZONE_OFFSET_FIELD: u32 = 2;
const ZONE_DST_SAVINGS_FIELD: u32 = 3;
const ANDROID_PLATFORM: u64 = 1;
const HOUR_12_CODE: u64 = 1;
const HOUR_24_CODE: u64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HourFormat {
    Hour12,
    Hour24,
}

impl HourFormat {
    fn code(self) -> u64 {
        match self {
            HourFormat::Hour12 => HOUR_12_CODE,
            HourFormat::Hour24 => HOUR_24_CODE,
        }
    }
}

/// A Java time zone: its id, standard (raw) offset and daylight-saving shift, both in seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeZone {
    pub id: String,
    pub offset_seconds: i32,
    pub dst_savings_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockTime {
    pub now: UnixSeconds,
    pub hour_format: HourFormat,
    pub zone: TimeZone,
}

/// AES, after every bind or login: the phone platform, Android being the only one documented, and its clock.
pub fn sync_runtime(clock: &ClockTime) -> Request {
    let mut phone_system = Vec::new();
    encode_varint_field(PLATFORM_FIELD, ANDROID_PLATFORM, &mut phone_system);
    let mut body = Vec::new();
    encode_bytes_field(PHONE_SYSTEM_FIELD, &phone_system, &mut body);
    encode_bytes_field(RUNTIME_CURRENT_TIME_FIELD, &current_time(clock), &mut body);
    Request {
        cmd: Cmd::SYNC_RUNTIME,
        body,
    }
}

/// AES, whenever the phone pushes its date and time settings.
pub fn set_clock_time(clock: &ClockTime) -> Request {
    let mut body = Vec::new();
    encode_bytes_field(CLOCK_CURRENT_TIME_FIELD, &current_time(clock), &mut body);
    Request {
        cmd: Cmd::SET_CLOCK_TIME,
        body,
    }
}

fn current_time(clock: &ClockTime) -> Vec<u8> {
    let mut time = Vec::new();
    encode_varint_field(TIMESTAMP_FIELD, u64::from(clock.now.0), &mut time);
    encode_varint_field(TIME_FORMAT_FIELD, clock.hour_format.code(), &mut time);
    encode_bytes_field(TIME_ZONE_FIELD, &time_zone(&clock.zone), &mut time);
    time
}

pub(super) fn decode_time_zone(bytes: &[u8]) -> Result<TimeZone, Error> {
    let fields = decode_fields(bytes)?;
    Ok(TimeZone {
        id: text(&fields, ZONE_ID_FIELD),
        offset_seconds: find_sint32(&fields, ZONE_OFFSET_FIELD).unwrap_or(0),
        dst_savings_seconds: number(&fields, ZONE_DST_SAVINGS_FIELD, "dst_savings")?,
    })
}

fn time_zone(zone: &TimeZone) -> Vec<u8> {
    let mut encoded = Vec::new();
    encode_bytes_field(ZONE_ID_FIELD, zone.id.as_bytes(), &mut encoded);
    encode_sint32_field(ZONE_OFFSET_FIELD, zone.offset_seconds, &mut encoded);
    encode_varint_field(
        ZONE_DST_SAVINGS_FIELD,
        u64::from(zone.dst_savings_seconds),
        &mut encoded,
    );
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn eight_in_the_morning_in_india(hour_format: HourFormat) -> ClockTime {
        ClockTime {
            now: UnixSeconds(1_795_919_400),
            hour_format,
            zone: TimeZone {
                id: "Asia/Kolkata".to_string(),
                offset_seconds: 19_800,
                dst_savings_seconds: 0,
            },
        }
    }

    #[test]
    fn syncs_the_android_platform_and_the_phone_clock() {
        assert_eq!(
            sync_runtime(&eight_in_the_morning_in_india(HourFormat::Hour24)),
            Request {
                cmd: Cmd::SYNC_RUNTIME,
                body: hex(concat!(
                    "0a020801121e08a89caed80610021a140a0c417369612f4b6f6c6b6174611",
                    "0b0b5021800"
                )),
            }
        );
    }

    #[test]
    fn reads_back_a_time_zone_it_writes() {
        let zone = TimeZone {
            id: "America/New_York".to_string(),
            offset_seconds: -18_000,
            dst_savings_seconds: 3_600,
        };

        assert_eq!(decode_time_zone(&time_zone(&zone)), Ok(zone));
    }

    #[test]
    fn sets_the_clock_with_a_12_hour_format() {
        assert_eq!(
            set_clock_time(&eight_in_the_morning_in_india(HourFormat::Hour12)),
            Request {
                cmd: Cmd::SET_CLOCK_TIME,
                body: hex(concat!(
                    "0a1e08a89caed80610011a140a0c417369612f4b6f6c6b61746110b0b502",
                    "1800"
                )),
            }
        );
    }
}
