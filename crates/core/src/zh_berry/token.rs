use std::fmt;

use super::Error;
use crate::session::SavedState;

const SAVED_STATE_VERSION: u8 = 1;

/// The token private 2 sends, by which the watch knows the phone it is bound to; kept out of `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct WatchToken(String);

impl WatchToken {
    /// A new token for a first bind; the vendor sends at most 100 ASCII characters.
    pub fn new(token: impl Into<String>) -> Self {
        WatchToken(token.into())
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        match state.0.split_first() {
            Some((&SAVED_STATE_VERSION, token)) => String::from_utf8(token.to_vec())
                .map(WatchToken)
                .map_err(|_| Error::InvalidSavedState),
            _ => Err(Error::InvalidSavedState),
        }
    }

    pub(super) fn to_saved_state(&self) -> SavedState {
        let mut bytes = vec![SAVED_STATE_VERSION];
        bytes.extend_from_slice(self.0.as_bytes());
        SavedState(bytes)
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for WatchToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "WatchToken({} characters)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_the_token_after_a_version_byte() {
        assert_eq!(
            WatchToken::new("a1b2").to_saved_state(),
            SavedState(vec![0x01, 0x61, 0x31, 0x62, 0x32])
        );
    }

    #[test]
    fn reads_back_the_token_it_saved() {
        let token = WatchToken::new("3f9c2a4711");

        assert_eq!(
            WatchToken::from_saved_state(&token.to_saved_state()),
            Ok(token)
        );
    }

    #[test]
    fn rejects_a_saved_state_of_another_version() {
        assert_eq!(
            WatchToken::from_saved_state(&SavedState(vec![0x02, 0x61])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_saved_token_that_is_not_text() {
        assert_eq!(
            WatchToken::from_saved_state(&SavedState(vec![0x01, 0xFF])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn keeps_the_token_out_of_debug() {
        assert_eq!(
            format!("{:?}", WatchToken::new("secret")),
            "WatchToken(6 characters)"
        );
    }
}
