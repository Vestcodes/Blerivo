use std::fmt;

use super::Error;
use super::sewear::{command, reply_fields};
use crate::protobuf::{encode_bytes_field, encode_varint_field, find_bytes, find_varint};
use crate::session::SavedState;
use crate::zh_common::nested;

const BINDING_CHECK: u64 = 0x11;
const BINDING_RESULT: u64 = 0x12;
const VERIFY_USER_NUMBER: u64 = 0x13;
const BIND_ACCOUNT_FIELD: u32 = 3;
const BIND_CHECK_FIELD: u32 = 2;
const BIND_RESULT_FIELD: u32 = 3;
const VERIFY_USER_NUMBER_FIELD: u32 = 6;
const VERIFY_RESULT_FIELD: u32 = 7;
const DEVICE_VERIFY_FIELD: u32 = 1;
const MAC_FIELD: u32 = 5;
const BIND_RESULT_TYPE_FIELD: u32 = 1;
const USER_ID_FIELD: u32 = 2;
const PHONE_TYPE_FIELD: u32 = 3;
const VERIFY_RESULT_TYPE_FIELD: u32 = 1;
const SUCCESS: u64 = 0;
const ANDROID: u64 = 0;
const REQUESTED: u64 = 1;
const SAVED_STATE_VERSION: u8 = 1;

/// The user id a bind leaves on the watch; the vendor app makes it from random characters and its user id.
#[derive(Clone, PartialEq, Eq)]
pub struct WatchToken(String);

impl WatchToken {
    pub fn new(token: String) -> Self {
        WatchToken(token)
    }

    /// Version 1, then the token as UTF-8.
    pub fn to_saved_state(&self) -> SavedState {
        SavedState([&[SAVED_STATE_VERSION], self.0.as_bytes()].concat())
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        match state.0.split_first() {
            Some((&SAVED_STATE_VERSION, token)) => String::from_utf8(token.to_vec())
                .map(WatchToken)
                .map_err(|_| Error::InvalidSavedState),
            _ => Err(Error::InvalidSavedState),
        }
    }
}

impl fmt::Debug for WatchToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("WatchToken").finish_non_exhaustive()
    }
}

/// Starts a new bind: the watch asks its wearer to confirm.
pub fn bind_check_command() -> Vec<u8> {
    let mut check = Vec::new();
    encode_varint_field(DEVICE_VERIFY_FIELD, REQUESTED, &mut check);
    bind_account_command(BINDING_CHECK, BIND_CHECK_FIELD, &check)
}

/// `true` when the wearer accepted: the vendor app binds only on `device_verify` with a MAC in the reply.
pub fn decode_bind_check(sewear: &[u8]) -> Result<bool, Error> {
    let fields = reply_fields(sewear, BINDING_CHECK)?;
    let account = nested(&fields, BIND_ACCOUNT_FIELD, "bind_account")?;
    let check = nested(&account, BIND_CHECK_FIELD, "bind_check")?;
    let verified = find_varint(&check, DEVICE_VERIFY_FIELD).unwrap_or(0) != 0;
    let has_mac = find_bytes(&check, MAC_FIELD).is_some_and(|mac| !mac.is_empty());
    Ok(verified && has_mac)
}

/// Completes a bind: the watch keeps the token as its user id.
pub fn bind_result_command(token: &WatchToken) -> Vec<u8> {
    let mut result = Vec::new();
    encode_varint_field(BIND_RESULT_TYPE_FIELD, SUCCESS, &mut result);
    encode_bytes_field(USER_ID_FIELD, token.0.as_bytes(), &mut result);
    encode_varint_field(PHONE_TYPE_FIELD, ANDROID, &mut result);
    bind_account_command(BINDING_RESULT, BIND_RESULT_FIELD, &result)
}

/// Sent when the watch reports it is bound, to check it holds this phone's token.
pub fn verify_user_number_command(token: &WatchToken) -> Vec<u8> {
    let mut account = Vec::new();
    encode_bytes_field(VERIFY_USER_NUMBER_FIELD, token.0.as_bytes(), &mut account);
    let mut sewear = command(VERIFY_USER_NUMBER);
    encode_bytes_field(BIND_ACCOUNT_FIELD, &account, &mut sewear);
    sewear
}

/// `true` when the watch holds the token; `false` means the wearer must bind again.
pub fn decode_verify_result(sewear: &[u8]) -> Result<bool, Error> {
    let fields = reply_fields(sewear, VERIFY_USER_NUMBER)?;
    let account = nested(&fields, BIND_ACCOUNT_FIELD, "bind_account")?;
    let result = nested(&account, VERIFY_RESULT_FIELD, "verify_result")?;
    Ok(find_varint(&result, VERIFY_RESULT_TYPE_FIELD).unwrap_or(0) != 0)
}

fn bind_account_command(command_id: u64, field: u32, message: &[u8]) -> Vec<u8> {
    let mut account = Vec::new();
    encode_bytes_field(field, message, &mut account);
    let mut sewear = command(command_id);
    encode_bytes_field(BIND_ACCOUNT_FIELD, &account, &mut sewear);
    sewear
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> WatchToken {
        WatchToken::new("c4e1f24217".to_owned())
    }

    #[test]
    fn asks_the_wearer_to_confirm_with_the_documented_template() {
        assert_eq!(
            bind_check_command(),
            vec![0x08, 0x11, 0x1A, 0x04, 0x12, 0x02, 0x08, 0x01]
        );
    }

    #[test]
    fn reads_an_accepted_bind_check() {
        let reply = [
            0x08, 0x11, 0x1A, 0x19, 0x12, 0x17, 0x08, 0x01, 0x18, 0x00, 0x2A, 0x11, 0x43, 0x30,
            0x3A, 0x46, 0x46, 0x3A, 0x45, 0x45, 0x3A, 0x30, 0x30, 0x3A, 0x30, 0x30, 0x3A, 0x30,
            0x31,
        ];

        assert_eq!(decode_bind_check(&reply), Ok(true));
    }

    #[test]
    fn reads_a_bind_check_without_device_verify_as_refused() {
        let reply = [
            0x08, 0x11, 0x1A, 0x19, 0x12, 0x17, 0x08, 0x00, 0x18, 0x01, 0x2A, 0x11, 0x43, 0x30,
            0x3A, 0x46, 0x46, 0x3A, 0x45, 0x45, 0x3A, 0x30, 0x30, 0x3A, 0x30, 0x30, 0x3A, 0x30,
            0x31,
        ];

        assert_eq!(decode_bind_check(&reply), Ok(false));
    }

    #[test]
    fn reads_a_bind_check_with_an_empty_mac_as_refused() {
        let reply = [0x08, 0x11, 0x1A, 0x06, 0x12, 0x04, 0x08, 0x01, 0x2A, 0x00];

        assert_eq!(decode_bind_check(&reply), Ok(false));
    }

    #[test]
    fn reads_a_bind_check_without_a_mac_as_refused() {
        let reply = [0x08, 0x11, 0x1A, 0x04, 0x12, 0x02, 0x08, 0x01];

        assert_eq!(decode_bind_check(&reply), Ok(false));
    }

    #[test]
    fn rejects_a_bind_check_reply_without_its_message() {
        assert_eq!(
            decode_bind_check(&[0x08, 0x11, 0x1A, 0x00]),
            Err(Error::MissingField {
                field: "bind_check"
            })
        );
    }

    #[test]
    fn completes_the_bind_with_success_the_token_and_android() {
        assert_eq!(
            bind_result_command(&token()),
            vec![
                0x08, 0x12, 0x1A, 0x12, 0x1A, 0x10, 0x08, 0x00, 0x12, 0x0A, 0x63, 0x34, 0x65, 0x31,
                0x66, 0x32, 0x34, 0x32, 0x31, 0x37, 0x18, 0x00
            ]
        );
    }

    #[test]
    fn verifies_the_stored_token_as_the_user_number() {
        assert_eq!(
            verify_user_number_command(&token()),
            vec![
                0x08, 0x13, 0x1A, 0x0C, 0x32, 0x0A, 0x63, 0x34, 0x65, 0x31, 0x66, 0x32, 0x34, 0x32,
                0x31, 0x37
            ]
        );
    }

    #[test]
    fn reads_a_verified_token() {
        let reply = [0x08, 0x13, 0x1A, 0x06, 0x3A, 0x04, 0x08, 0x01, 0x10, 0x01];

        assert_eq!(decode_verify_result(&reply), Ok(true));
    }

    #[test]
    fn reads_a_rejected_token() {
        let reply = [0x08, 0x13, 0x1A, 0x06, 0x3A, 0x04, 0x08, 0x00, 0x10, 0x01];

        assert_eq!(decode_verify_result(&reply), Ok(false));
    }

    #[test]
    fn rejects_a_verify_reply_without_a_result() {
        assert_eq!(
            decode_verify_result(&[0x08, 0x13, 0x1A, 0x00]),
            Err(Error::MissingField {
                field: "verify_result"
            })
        );
    }

    #[test]
    fn saves_version_1_then_the_token() {
        assert_eq!(
            token().to_saved_state(),
            SavedState(b"\x01c4e1f24217".to_vec())
        );
    }

    #[test]
    fn reads_back_the_token_it_saved() {
        assert_eq!(
            WatchToken::from_saved_state(&token().to_saved_state()),
            Ok(token())
        );
    }

    #[test]
    fn rejects_a_saved_token_of_another_version() {
        assert_eq!(
            WatchToken::from_saved_state(&SavedState(b"\x02c4e1".to_vec())),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_saved_token_that_is_not_utf8() {
        assert_eq!(
            WatchToken::from_saved_state(&SavedState(vec![0x01, 0xFF])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_an_empty_saved_state() {
        assert_eq!(
            WatchToken::from_saved_state(&SavedState(Vec::new())),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn keeps_the_token_out_of_debug_output() {
        assert_eq!(format!("{:?}", token()), "WatchToken { .. }");
    }
}
