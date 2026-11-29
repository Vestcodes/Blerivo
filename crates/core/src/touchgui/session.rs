use super::bytes::byte_at;
use super::{Error, encode_short_frame};
use crate::time::{LocalDate, LocalDateTime, UtcOffset};

const SET_COMMAND: u8 = 0x03;
const BIND_COMMAND: u8 = 0x04;
const BIND_KEY: u8 = 0x01;
const UNBIND_KEY: u8 = 0x02;
const TIME_KEY: u8 = 0x01;
const USER_PROFILE_KEY: u8 = 0x10;

const BIND_PAYLOAD: [u8; 4] = [0xF3, 0x00, 0x00, 0x00];
const BIND_ACCEPTED: u8 = 0;
const RESULT_OFFSET: usize = 0;
const RANDOM_LENGTH_OFFSET: usize = 1;
const RANDOM_KIND_OFFSET: usize = 2;
const RANDOM_DATA_OFFSET: usize = 3;
const NO_RANDOM: u8 = 0;

const KEEP_DATA_UNBIND: u8 = 0x55;
const PADDED_PAYLOAD_LENGTH: usize = 18;

const RESERVED_TIME_BYTES: [u8; 4] = [0; 4];
const NO_ZONE: i16 = 0;
const MINUTES_PER_DAY: i16 = 1440;
const FIRST_SIGNED_ZONE_VERSION: u16 = 787;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindOutcome {
    Accepted,
    /// NoiseFit disconnects on any other code; the vendor names neither 1 nor 2.
    Refused {
        code: u8,
    },
}

/// Random bytes some watches add to the bind reply; NoiseFit ignores them and the vendor does not explain them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindRandom {
    pub kind: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindResult {
    pub outcome: BindOutcome,
    pub random: Option<BindRandom>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gender {
    Female = 0,
    Male = 1,
}

/// The vendor states no units: NoiseFit sends its stored height (read as centimetres) and weight as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserProfile {
    pub raw_height: u8,
    pub raw_weight: u16,
    pub gender: Gender,
    pub birth_date: LocalDate,
}

/// Sent on every connect, a new pairing included; there is no PIN or bonding.
pub fn bind_request() -> Vec<u8> {
    encode_short_frame(BIND_COMMAND, BIND_KEY, &BIND_PAYLOAD).expect("a bind request fits a frame")
}

pub fn decode_bind_result(payload: &[u8]) -> Result<BindResult, Error> {
    let outcome = match byte_at(payload, RESULT_OFFSET)? {
        BIND_ACCEPTED => BindOutcome::Accepted,
        code => BindOutcome::Refused { code },
    };
    Ok(BindResult {
        outcome,
        random: bind_random(payload)?,
    })
}

fn bind_random(payload: &[u8]) -> Result<Option<BindRandom>, Error> {
    let length = byte_at(payload, RANDOM_LENGTH_OFFSET)?;
    if length == NO_RANDOM {
        return Ok(None);
    }
    let end = RANDOM_DATA_OFFSET + usize::from(length);
    let data = payload
        .get(RANDOM_DATA_OFFSET..end)
        .ok_or(Error::PayloadTooShort {
            length: payload.len(),
            needed: end,
        })?;
    Ok(Some(BindRandom {
        kind: byte_at(payload, RANDOM_KIND_OFFSET)?,
        data: data.to_vec(),
    }))
}

/// The unbind NoiseFit sends when the user removes the watch, before it drops the Android bond.
pub fn unbind_request() -> Vec<u8> {
    let mut payload = vec![KEEP_DATA_UNBIND];
    payload.resize(PADDED_PAYLOAD_LENGTH, 0);
    encode_short_frame(BIND_COMMAND, UNBIND_KEY, &payload).expect("an unbind request fits a frame")
}

/// Local wall-clock time for watches that are not V3, which take no zone.
pub fn set_time_request(time: LocalDateTime) -> Vec<u8> {
    time_request(time, NO_ZONE)
}

/// Local time and the standard zone offset, without daylight saving; before protocol version 787 an offset of 0 or
/// less is sent a day later.
pub fn set_v3_time_request(
    time: LocalDateTime,
    offset: UtcOffset,
    protocol_version: u16,
) -> Vec<u8> {
    let shifted = protocol_version < FIRST_SIGNED_ZONE_VERSION && offset.minutes <= 0;
    let zone_minutes = if shifted {
        offset.minutes + MINUTES_PER_DAY
    } else {
        offset.minutes
    };
    time_request(time, zone_minutes)
}

fn time_request(time: LocalDateTime, zone_minutes: i16) -> Vec<u8> {
    let date = LocalDate {
        year: time.year,
        month: time.month,
        day: time.day,
    };
    let payload = [
        &time.year.to_le_bytes()[..],
        &[
            time.month,
            time.day,
            time.hour,
            time.minute,
            time.second,
            date.weekday().days_from_monday(),
        ],
        &RESERVED_TIME_BYTES,
        &zone_minutes.to_le_bytes(),
    ]
    .concat();
    encode_short_frame(SET_COMMAND, TIME_KEY, &payload).expect("a set time request fits a frame")
}

pub fn set_user_profile_request(profile: &UserProfile) -> Vec<u8> {
    let birth = profile.birth_date;
    let payload = [
        &[profile.raw_height][..],
        &profile.raw_weight.to_le_bytes(),
        &[profile.gender as u8],
        &birth.year.to_le_bytes(),
        &[birth.month, birth.day],
    ]
    .concat();
    encode_short_frame(SET_COMMAND, USER_PROFILE_KEY, &payload)
        .expect("a user profile fits a frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_10_05_30: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 10,
        minute: 5,
        second: 30,
    };
    const PROFILE: UserProfile = UserProfile {
        raw_height: 170,
        raw_weight: 70,
        gender: Gender::Male,
        birth_date: LocalDate {
            year: 1990,
            month: 5,
            day: 17,
        },
    };

    fn zone_bytes(offset_minutes: i16, protocol_version: u16) -> Vec<u8> {
        let offset = UtcOffset {
            minutes: offset_minutes,
        };
        set_v3_time_request(NOVEMBER_29_2026_10_05_30, offset, protocol_version)[14..].to_vec()
    }

    #[test]
    fn builds_the_documented_bind_request() {
        assert_eq!(bind_request(), vec![0x04, 0x01, 0xF3, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn accepts_a_bind_with_result_0() {
        assert_eq!(
            decode_bind_result(&[0x00, 0x00]),
            Ok(BindResult {
                outcome: BindOutcome::Accepted,
                random: None,
            })
        );
    }

    #[test]
    fn keeps_any_other_bind_result_as_refused() {
        assert_eq!(
            decode_bind_result(&[0x02, 0x00]).map(|result| result.outcome),
            Ok(BindOutcome::Refused { code: 2 })
        );
    }

    #[test]
    fn keeps_the_random_bytes_of_a_bind_reply() {
        assert_eq!(
            decode_bind_result(&[0x00, 0x03, 0x07, 0xAA, 0xBB, 0xCC]).map(|result| result.random),
            Ok(Some(BindRandom {
                kind: 0x07,
                data: vec![0xAA, 0xBB, 0xCC],
            }))
        );
    }

    #[test]
    fn rejects_random_bytes_cut_short() {
        assert_eq!(
            decode_bind_result(&[0x00, 0x03, 0x07, 0xAA]),
            Err(Error::PayloadTooShort {
                length: 4,
                needed: 6
            })
        );
    }

    #[test]
    fn pads_the_unbind_noisefit_sends_to_20_bytes() {
        let mut expected = vec![0x04, 0x02, 0x55];
        expected.resize(20, 0);

        assert_eq!(unbind_request(), expected);
    }

    #[test]
    fn sets_the_time_with_a_monday_based_weekday_and_no_zone() {
        assert_eq!(
            set_time_request(NOVEMBER_29_2026_10_05_30),
            vec![
                0x03, 0x01, 0xEA, 0x07, 0x0B, 0x1D, 0x0A, 0x05, 0x1E, 0x06, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00
            ]
        );
    }

    #[test]
    fn sends_a_positive_zone_as_it_is() {
        assert_eq!(zone_bytes(330, 786), vec![0x4A, 0x01]);
    }

    #[test]
    fn sends_a_negative_zone_a_day_later_before_version_787() {
        assert_eq!(zone_bytes(-300, 786), vec![0x74, 0x04]);
    }

    #[test]
    fn sends_utc_a_day_later_before_version_787() {
        assert_eq!(zone_bytes(0, 786), vec![0xA0, 0x05]);
    }

    #[test]
    fn sends_a_negative_zone_as_it_is_from_version_787() {
        assert_eq!(zone_bytes(-300, 787), vec![0xD4, 0xFE]);
    }

    #[test]
    fn writes_the_user_profile() {
        assert_eq!(
            set_user_profile_request(&PROFILE),
            vec![0x03, 0x10, 0xAA, 0x46, 0x00, 0x01, 0xC6, 0x07, 0x05, 0x11]
        );
    }

    #[test]
    fn writes_female_as_0() {
        let female = UserProfile {
            gender: Gender::Female,
            ..PROFILE
        };

        assert_eq!(set_user_profile_request(&female)[5], 0x00);
    }
}
