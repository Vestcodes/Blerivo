use super::{Channel, Cmd, Error, Request};
use crate::protobuf::{encode_bytes_field, encode_int32_field};
use crate::time::UnixSeconds;

const UTC_TIME_FIELD: u32 = 1;
const DEVIATION_FIELD: u32 = 2;
const DAYLIGHT_FIELD: u32 = 3;
const TIMEZONE_ID_FIELD: u32 = 4;

/// The phone's clock: `offset_seconds` includes daylight saving; the watch takes zone ids of up to 32 bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeParam {
    pub now: UnixSeconds,
    pub offset_seconds: i32,
    pub daylight_saving: bool,
    pub zone_id: String,
}

/// RC4, after every bind or login and on each app time push; the time is an int32, so it ends in 2038.
pub fn set_time_param(time: &TimeParam) -> Result<Request, Error> {
    let now = i32::try_from(time.now.0).map_err(|_| Error::ValueOutOfRange {
        field: "utc_time",
        value: u64::from(time.now.0),
    })?;
    let mut body = Vec::new();
    encode_int32_field(UTC_TIME_FIELD, now, &mut body);
    encode_int32_field(DEVIATION_FIELD, time.offset_seconds, &mut body);
    encode_int32_field(DAYLIGHT_FIELD, i32::from(time.daylight_saving), &mut body);
    encode_bytes_field(TIMEZONE_ID_FIELD, time.zone_id.as_bytes(), &mut body);
    Ok(Request {
        cmd: Cmd::DEV_SET_TIME_PARAM,
        channel: Channel::Rc4,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EIGHT_IN_INDIA: UnixSeconds = UnixSeconds(1_795_919_400);

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn time(offset_seconds: i32, daylight_saving: bool, zone_id: &str) -> TimeParam {
        TimeParam {
            now: EIGHT_IN_INDIA,
            offset_seconds,
            daylight_saving,
            zone_id: zone_id.to_string(),
        }
    }

    #[test]
    fn pushes_the_time_and_zone_over_rc4() {
        assert_eq!(
            set_time_param(&time(19_800, false, "Asia/Kolkata")),
            Ok(Request {
                cmd: Cmd::DEV_SET_TIME_PARAM,
                channel: Channel::Rc4,
                body: hex("08a89caed80610d89a011800220c417369612f4b6f6c6b617461"),
            })
        );
    }

    #[test]
    fn sign_extends_a_negative_offset_and_flags_daylight_saving() {
        assert_eq!(
            set_time_param(&time(-14_400, true, "America/New_York")).map(|request| request.body),
            Ok(hex(concat!(
                "08a89caed80610c08fffffffffffffff0118012210416d65726963612f4e65775f596f72",
                "6b"
            )))
        );
    }

    #[test]
    fn refuses_a_time_past_the_int32_range() {
        let after_2038 = TimeParam {
            now: UnixSeconds(2_147_483_648),
            ..time(0, false, "UTC")
        };

        assert_eq!(
            set_time_param(&after_2038),
            Err(Error::ValueOutOfRange {
                field: "utc_time",
                value: 2_147_483_648
            })
        );
    }
}
