//! First-bind values the core leaves to the caller to draw at random.

use blerivo_core::noise_wear::{AppKeyPair, SessionNumbers};
use blerivo_core::ryeex::Token;
use blerivo_core::sma::DeviceId;

use crate::session::SessionError;

/// SMA device ids stay below 2^31 - 1, the watch reading them as signed 32-bit values.
const SMA_DEVICE_ID_LIMIT: u32 = i32::MAX as u32;
const RYEEX_TOKEN_LENGTH: usize = 12;
const P256_SECRET_LENGTH: usize = 32;
/// Written as 32 hex characters, within the 100 ASCII characters ZH Berry allows.
const TOKEN_TEXT_BYTES: usize = 16;

pub(crate) fn sma_device_id() -> Result<DeviceId, SessionError> {
    Ok(DeviceId(random_u32()? % SMA_DEVICE_ID_LIMIT))
}

pub(crate) fn ryeex_token() -> Result<Token, SessionError> {
    let bytes: [u8; RYEEX_TOKEN_LENGTH] = random_bytes()?;
    Ok(Token::from_bytes(&bytes).expect("twelve bytes make a Ryeex token"))
}

/// Draws again in the rare case the scalar is zero or not below the P-256 group order.
pub(crate) fn noise_wear_key_pair() -> Result<AppKeyPair, SessionError> {
    loop {
        let secret: [u8; P256_SECRET_LENGTH] = random_bytes()?;
        if let Ok(key_pair) = AppKeyPair::from_secret(&secret) {
            return Ok(key_pair);
        }
    }
}

pub(crate) fn noise_wear_session_numbers() -> Result<SessionNumbers, SessionError> {
    Ok(SessionNumbers::starting_at(u16::from_be_bytes(
        random_bytes()?,
    )))
}

/// The text token a ZH watch keeps after a bind, which the app makes up.
pub(crate) fn token_text() -> Result<String, SessionError> {
    let bytes: [u8; TOKEN_TEXT_BYTES] = random_bytes()?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn random_u32() -> Result<u32, SessionError> {
    getrandom::u32().map_err(unavailable)
}

fn random_bytes<const LENGTH: usize>() -> Result<[u8; LENGTH], SessionError> {
    let mut bytes = [0; LENGTH];
    getrandom::fill(&mut bytes).map_err(unavailable)?;
    Ok(bytes)
}

fn unavailable(error: getrandom::Error) -> SessionError {
    SessionError::RandomnessUnavailable {
        message: error.to_string(),
    }
}
