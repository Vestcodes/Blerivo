use super::{Error, Token};
use crate::session::SavedState;

const SAVED_STATE_VERSION: u8 = 1;

/// What the app keeps after a bind: version 1, then the 12-byte token every later login needs.
pub fn to_saved_state(token: &Token) -> SavedState {
    SavedState([&[SAVED_STATE_VERSION][..], &token.bytes()].concat())
}

pub fn from_saved_state(state: &SavedState) -> Result<Token, Error> {
    match state.0.split_first() {
        Some((&SAVED_STATE_VERSION, token)) => {
            Token::from_bytes(token).map_err(|_| Error::InvalidSavedState)
        }
        _ => Err(Error::InvalidSavedState),
    }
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

    fn token() -> Token {
        Token::from_bytes(&hex("000102030405060708090a0b")).unwrap()
    }

    #[test]
    fn writes_version_1_then_the_token() {
        assert_eq!(
            to_saved_state(&token()),
            SavedState(hex("01000102030405060708090a0b"))
        );
    }

    #[test]
    fn reads_back_the_token_it_saved() {
        assert_eq!(from_saved_state(&to_saved_state(&token())), Ok(token()));
    }

    #[test]
    fn rejects_a_state_of_another_version() {
        assert_eq!(
            from_saved_state(&SavedState(hex("02000102030405060708090a0b"))),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_state_cut_short_inside_the_token() {
        assert_eq!(
            from_saved_state(&SavedState(hex("01000102030405060708090a"))),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_an_empty_state() {
        assert_eq!(
            from_saved_state(&SavedState(Vec::new())),
            Err(Error::InvalidSavedState)
        );
    }
}
