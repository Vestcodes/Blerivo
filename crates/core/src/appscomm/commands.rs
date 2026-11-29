use super::fields::{require_exact_length, require_length, u16_le};
use super::{Error, Request, encode_frame};
use crate::time::{LocalDateTime, UtcOffset};

const DEVICE_TIME: u8 = 0x04;
const BATTERY: u8 = 0x08;
const USER_INFO: u8 = 0x30;
const BIND_START: u8 = 0x93;
const INIT: u8 = 0x94;
const NORMAL_BIND: u8 = 0x01;
const QR_CODE_BIND: u8 = 0x02;
const BIND_DONE: u8 = 0x01;
const QUERY: u8 = 0x00;
const INITIALISED: u8 = 1;
const RESERVED: u8 = 0x00;
const NOISEFIT_TIME_FLAG: u8 = 0x01;
const EAST_OF_UTC: u8 = 1;
const WEST_OF_UTC: u8 = 0;
const ACK_LENGTH: usize = 2;
const DEVICE_TIME_LENGTH: usize = 7;
const ACK_SUCCEEDED: u8 = 0;
const ACK_FAILED: u8 = 1;
const ACK_UNPARSED: u8 = 2;

/// The command and action byte of the watch's live heart-rate frames on 8004.
pub const LIVE_HEART_RATE: u8 = 0xE2;

/// Appscomm's own coding: 1 female, 0 male.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sex {
    Male = 0,
    Female = 1,
}

/// Height in centimetres and weight in hectograms (tenths of a kilogram), as NoiseFit writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserProfile {
    pub sex: Sex,
    pub age_years: u8,
    pub height_centimetres: u8,
    pub weight_hectograms: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckStatus {
    Succeeded,
    Failed,
    Unparsed,
    Other(u8),
}

/// The general acknowledgement: command 01, action 81, naming the command it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ack {
    pub command: u8,
    pub status: AckStatus,
}

/// Asked on every reconnect; a watch that is not initialised needs a new bind.
pub fn check_init_request() -> Vec<u8> {
    command(INIT, Request::Get, QUERY)
}

pub fn bind_start_request() -> Vec<u8> {
    command(BIND_START, Request::Set, NORMAL_BIND)
}

pub fn qr_code_bind_start_request() -> Vec<u8> {
    command(BIND_START, Request::Set, QR_CODE_BIND)
}

/// Sent once the watch acknowledges a bind start.
pub fn bind_end_request() -> Vec<u8> {
    command(INIT, Request::Set, BIND_DONE)
}

pub fn battery_request() -> Vec<u8> {
    command(BATTERY, Request::Get, QUERY)
}

pub fn device_time_request() -> Vec<u8> {
    command(DEVICE_TIME, Request::Get, QUERY)
}

fn command(command: u8, request: Request, argument: u8) -> Vec<u8> {
    encode_frame(command, request, &[argument]).expect("a one-byte payload always fits a frame")
}

/// Local wall-clock time plus the absolute UTC offset after a sign byte, 0 west and 1 east as the SDK codes it;
/// NoiseFit always sends 1.
pub fn set_time_command(local: LocalDateTime, offset: UtcOffset) -> Result<Vec<u8>, Error> {
    let offset_hours =
        u8::try_from(offset.whole_hours()).map_err(|_| Error::UtcOffsetOutOfRange {
            minutes: offset.minutes,
        })?;
    let offset_minutes =
        u8::try_from(offset.remaining_minutes()).expect("minutes past the hour fit a byte");
    let sign = if offset.is_negative() {
        WEST_OF_UTC
    } else {
        EAST_OF_UTC
    };
    let mut payload = local.year.to_le_bytes().to_vec();
    payload.extend_from_slice(&[
        local.month,
        local.day,
        local.hour,
        local.minute,
        local.second,
        RESERVED,
        NOISEFIT_TIME_FLAG,
        sign,
        offset_hours,
        offset_minutes,
    ]);
    encode_frame(DEVICE_TIME, Request::Set, &payload)
}

pub fn set_user_info_command(profile: UserProfile) -> Vec<u8> {
    let mut payload = vec![
        profile.sex as u8,
        profile.age_years,
        profile.height_centimetres,
    ];
    payload.extend_from_slice(&profile.weight_hectograms.to_le_bytes());
    encode_frame(USER_INFO, Request::Set, &payload)
        .expect("a five-byte payload always fits a frame")
}

pub fn decode_ack(payload: &[u8]) -> Result<Ack, Error> {
    require_exact_length(payload, ACK_LENGTH)?;
    Ok(Ack {
        command: payload[0],
        status: match payload[1] {
            ACK_SUCCEEDED => AckStatus::Succeeded,
            ACK_FAILED => AckStatus::Failed,
            ACK_UNPARSED => AckStatus::Unparsed,
            other => AckStatus::Other(other),
        },
    })
}

/// True when the watch is bound; NoiseFit factory-resets a watch that answers anything else.
pub fn decode_init_state(payload: &[u8]) -> Result<bool, Error> {
    require_length(payload, 1)?;
    Ok(payload[0] == INITIALISED)
}

/// The level byte; the facts infer, but don't state, that it is a percentage.
pub fn decode_battery(payload: &[u8]) -> Result<u8, Error> {
    require_exact_length(payload, 1)?;
    Ok(payload[0])
}

pub fn decode_device_time(payload: &[u8]) -> Result<LocalDateTime, Error> {
    require_length(payload, DEVICE_TIME_LENGTH)?;
    Ok(LocalDateTime {
        year: u16_le(payload, 0),
        month: payload[2],
        day: payload[3],
        hour: payload[4],
        minute: payload[5],
        second: payload[6],
    })
}

pub fn decode_live_heart_rate(payload: &[u8]) -> Result<u8, Error> {
    require_length(payload, 1)?;
    Ok(payload[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_14_05_30: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 14,
        minute: 5,
        second: 30,
    };

    #[test]
    fn builds_the_documented_session_requests() {
        let requests = vec![
            check_init_request(),
            bind_start_request(),
            qr_code_bind_start_request(),
            bind_end_request(),
            battery_request(),
            device_time_request(),
        ];

        assert_eq!(
            requests,
            vec![
                vec![0x6F, 0x94, 0x70, 0x01, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x93, 0x71, 0x01, 0x00, 0x01, 0x8F],
                vec![0x6F, 0x93, 0x71, 0x01, 0x00, 0x02, 0x8F],
                vec![0x6F, 0x94, 0x71, 0x01, 0x00, 0x01, 0x8F],
                vec![0x6F, 0x08, 0x70, 0x01, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x04, 0x70, 0x01, 0x00, 0x00, 0x8F],
            ]
        );
    }

    #[test]
    fn sets_local_time_with_the_india_offset() {
        assert_eq!(
            set_time_command(NOVEMBER_29_2026_14_05_30, UtcOffset { minutes: 330 }),
            Ok(vec![
                0x6F, 0x04, 0x71, 0x0C, 0x00, 0xEA, 0x07, 0x0B, 0x1D, 0x0E, 0x05, 0x1E, 0x00, 0x01,
                0x01, 0x05, 0x1E, 0x8F
            ])
        );
    }

    #[test]
    fn marks_an_offset_west_of_utc() {
        let Ok(frame) = set_time_command(NOVEMBER_29_2026_14_05_30, UtcOffset { minutes: -210 })
        else {
            panic!("expected a frame");
        };

        assert_eq!(frame[14..17], [0x00, 0x03, 0x1E]);
    }

    #[test]
    fn rejects_an_offset_beyond_255_hours() {
        assert_eq!(
            set_time_command(NOVEMBER_29_2026_14_05_30, UtcOffset { minutes: 15_360 }),
            Err(Error::UtcOffsetOutOfRange { minutes: 15_360 })
        );
    }

    #[test]
    fn writes_the_user_profile_with_weight_in_tenths_of_a_kilogram() {
        let profile = UserProfile {
            sex: Sex::Female,
            age_years: 30,
            height_centimetres: 165,
            weight_hectograms: 585,
        };

        assert_eq!(
            set_user_info_command(profile),
            vec![
                0x6F, 0x30, 0x71, 0x05, 0x00, 0x01, 0x1E, 0xA5, 0x49, 0x02, 0x8F
            ]
        );
    }

    #[test]
    fn decodes_a_failed_ack_for_its_command() {
        assert_eq!(
            decode_ack(&[0x04, 0x01]),
            Ok(Ack {
                command: 0x04,
                status: AckStatus::Failed
            })
        );
    }

    #[test]
    fn maps_every_documented_ack_status() {
        let statuses: Vec<_> = [0x00, 0x02, 0x32]
            .into_iter()
            .map(|status| decode_ack(&[0x04, status]).map(|ack| ack.status))
            .collect();

        assert_eq!(
            statuses,
            vec![
                Ok(AckStatus::Succeeded),
                Ok(AckStatus::Unparsed),
                Ok(AckStatus::Other(0x32))
            ]
        );
    }

    #[test]
    fn rejects_an_ack_without_its_status() {
        assert_eq!(
            decode_ack(&[0x04]),
            Err(Error::UnexpectedPayloadLength {
                length: 1,
                expected: 2
            })
        );
    }

    #[test]
    fn reads_init_flag_1_as_initialised() {
        assert_eq!(decode_init_state(&[1]), Ok(true));
    }

    #[test]
    fn reads_any_other_init_flag_as_not_initialised() {
        assert_eq!(decode_init_state(&[2]), Ok(false));
    }

    #[test]
    fn rejects_an_empty_init_state() {
        assert_eq!(
            decode_init_state(&[]),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    #[test]
    fn decodes_the_battery_level() {
        assert_eq!(decode_battery(&[87]), Ok(87));
    }

    #[test]
    fn rejects_a_battery_reply_longer_than_one_byte() {
        assert_eq!(
            decode_battery(&[87, 0]),
            Err(Error::UnexpectedPayloadLength {
                length: 2,
                expected: 1
            })
        );
    }

    #[test]
    fn decodes_the_watch_clock() {
        assert_eq!(
            decode_device_time(&[0xEA, 0x07, 0x0B, 0x1D, 0x0E, 0x05, 0x1E]),
            Ok(NOVEMBER_29_2026_14_05_30)
        );
    }

    #[test]
    fn rejects_a_cut_watch_clock() {
        assert_eq!(
            decode_device_time(&[0xEA, 0x07, 0x0B, 0x1D, 0x0E, 0x05]),
            Err(Error::PayloadTooShort {
                length: 6,
                minimum: 7
            })
        );
    }

    #[test]
    fn decodes_a_live_heart_rate() {
        assert_eq!(decode_live_heart_rate(&[76]), Ok(76));
    }

    #[test]
    fn rejects_an_empty_live_heart_rate() {
        assert_eq!(
            decode_live_heart_rate(&[]),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }
}
