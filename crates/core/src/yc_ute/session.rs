use super::{Command, Error};
use crate::time::LocalDateTime;

const SET_TIME: u8 = 0xA3;
const BIND: u8 = 0x33;
const SEND_ACCOUNT_ID: u8 = 0x02;
const BIND_RESULT: u8 = 0x04;

/// The watch keeps local wall-clock time and takes no time zone.
pub fn set_time_command(time: LocalDateTime) -> Command {
    let mut bytes = vec![SET_TIME];
    bytes.extend_from_slice(&time.year.to_be_bytes());
    bytes.extend_from_slice(&[time.month, time.day, time.hour, time.minute, time.second]);
    Command::main(bytes)
}

/// Any frame starting a3 confirms the clock was set.
pub fn is_time_set(frame: &[u8]) -> bool {
    frame.first() == Some(&SET_TIME)
}

/// Only for watches with `ACCOUNT_BIND`; the watch answers with a `BindResult`.
pub fn bind_account_command(account_id: u32) -> Command {
    let mut bytes = vec![BIND, SEND_ACCOUNT_ID];
    bytes.extend_from_slice(&account_id.to_be_bytes());
    Command::main(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindResult {
    /// The id matches the bound one and the watch goes on with the session.
    Matched,
    ConfirmedOnWatch,
    ValidId,
    InvalidId,
    CancelledOnWatch,
    Unknown(u8),
}

impl From<u8> for BindResult {
    fn from(code: u8) -> Self {
        match code {
            1 => BindResult::Matched,
            2 => BindResult::ConfirmedOnWatch,
            3 => BindResult::ValidId,
            4 => BindResult::InvalidId,
            5 => BindResult::CancelledOnWatch,
            other => BindResult::Unknown(other),
        }
    }
}

pub fn decode_bind_result(frame: &[u8]) -> Result<BindResult, Error> {
    match frame {
        [BIND, BIND_RESULT, code] => Ok(BindResult::from(*code)),
        _ => Err(Error::UnexpectedFrame {
            frame: frame.to_vec(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yc_ute::Channel;

    #[test]
    fn builds_the_documented_set_time_frame() {
        let time = LocalDateTime {
            year: 2026,
            month: 10,
            day: 31,
            hour: 12,
            minute: 34,
            second: 56,
        };

        assert_eq!(
            set_time_command(time),
            Command {
                channel: Channel::Main,
                bytes: vec![0xA3, 0x07, 0xEA, 0x0A, 0x1F, 0x0C, 0x22, 0x38]
            }
        );
    }

    #[test]
    fn takes_any_a3_frame_as_the_time_ack() {
        assert!(is_time_set(&[0xA3, 0x01]));
    }

    #[test]
    fn does_not_take_another_frame_as_the_time_ack() {
        assert!(!is_time_set(&[0xA9]));
    }

    #[test]
    fn sends_the_account_id_big_endian_after_33_02() {
        assert_eq!(
            bind_account_command(0x0102_0304).bytes,
            vec![0x33, 0x02, 0x01, 0x02, 0x03, 0x04]
        );
    }

    #[test]
    fn reads_the_documented_matched_bind_result() {
        assert_eq!(
            decode_bind_result(&[0x33, 0x04, 0x01]),
            Ok(BindResult::Matched)
        );
    }

    #[test]
    fn maps_every_documented_bind_result() {
        let results: Vec<BindResult> = (1..=6).map(BindResult::from).collect();

        assert_eq!(
            results,
            vec![
                BindResult::Matched,
                BindResult::ConfirmedOnWatch,
                BindResult::ValidId,
                BindResult::InvalidId,
                BindResult::CancelledOnWatch,
                BindResult::Unknown(6)
            ]
        );
    }

    #[test]
    fn rejects_a_frame_that_is_not_a_bind_result() {
        assert_eq!(
            decode_bind_result(&[0x33, 0x05, 0x01]),
            Err(Error::UnexpectedFrame {
                frame: vec![0x33, 0x05, 0x01]
            })
        );
    }
}
