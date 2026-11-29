use std::fmt;

use super::cipher::{TOKEN_LENGTH, rc4};
use super::{Error, Token};

const REGISTER_SESSION_START: u32 = 0xDE85_CA91;
const REGISTER_SESSION_END: u32 = 0xFA54_AB93;
const LOGIN_SESSION_START: u32 = 0xCD43_BC01;
const LOGIN_ENCRYPT_DATA: u32 = 0x93BF_AC0A;
const LOGIN_ACK: u32 = 0x369A_58CA;
/// NoiseFit never changes the product id the Mi-IO keys mix in.
const PRODUCT_ID: u16 = 911;
const TICK_KEY_LENGTH: usize = 4;

type Word = [u8; 4];

/// The watch's Bluetooth address in printed order: `C8:0F:10:12:34:56` is `[0xC8, 0x0F, 0x10, 0x12, 0x34, 0x56]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacAddress(pub [u8; 6]);

/// Written with response to FE95 / 0x0010 to open a bind's register session.
pub fn register_session_start() -> Word {
    REGISTER_SESSION_START.to_le_bytes()
}

/// The token for FE95 / 0x0001, RC4-sealed with MixA of the address.
pub fn register_token(address: MacAddress, token: &Token) -> [u8; TOKEN_LENGTH] {
    let mut sealed = token.bytes();
    rc4(&mix_a(address), &mut sealed);
    sealed
}

/// The watch proves it derived both keys: RC4 with MixB of RC4 with MixA of its answer is the token.
pub fn check_register_answer(
    address: MacAddress,
    token: &Token,
    answer: &[u8],
) -> Result<(), Error> {
    let mut opened = answer.to_vec();
    rc4(&mix_a(address), &mut opened);
    rc4(&mix_b(address), &mut opened);
    if opened == token.bytes() {
        Ok(())
    } else {
        Err(Error::RegisterAnswerMismatch)
    }
}

/// Closes the register session; the link then counts as logged in.
pub fn register_session_end(token: &Token) -> Word {
    let mut word = REGISTER_SESSION_END.to_le_bytes();
    token.apply(&mut word);
    word
}

/// Written with response to FE95 / 0x0010 on every reconnect; the watch answers with a tick.
pub fn login_session_start() -> Word {
    LOGIN_SESSION_START.to_le_bytes()
}

/// K, the key of one login's proof and ack.
#[derive(Clone, PartialEq, Eq)]
pub struct LoginKey([u8; TOKEN_LENGTH]);

impl LoginKey {
    /// The token with bytes 0 to 3 XOR the first 4 bytes of RC4(token, tick); a tick has at least 4 bytes.
    pub fn derive(token: &Token, tick: &[u8]) -> Result<Self, Error> {
        let mut tick_key: [u8; TICK_KEY_LENGTH] = tick
            .get(..TICK_KEY_LENGTH)
            .and_then(|head| head.try_into().ok())
            .ok_or(Error::TickTooShort { length: tick.len() })?;
        token.apply(&mut tick_key);
        let mut key = token.bytes();
        key.iter_mut()
            .zip(tick_key)
            .for_each(|(byte, mask)| *byte ^= mask);
        Ok(LoginKey(key))
    }

    /// Written to FE95 / 0x0001.
    pub fn proof(&self) -> Word {
        let mut word = LOGIN_ENCRYPT_DATA.to_le_bytes();
        rc4(&self.0, &mut word);
        word
    }

    /// The watch's answer opens to the login ack word, or the token is wrong.
    pub fn check_ack(&self, value: &[u8]) -> Result<(), Error> {
        let mut opened = value.to_vec();
        rc4(&self.0, &mut opened);
        if opened == LOGIN_ACK.to_le_bytes() {
            Ok(())
        } else {
            Err(Error::LoginRejected)
        }
    }
}

impl fmt::Debug for LoginKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("LoginKey").finish_non_exhaustive()
    }
}

/// m5 m3 m0 p0 p0 m1 m0 m4, with p the product id little-endian.
fn mix_a(MacAddress(m): MacAddress) -> [u8; 8] {
    let [p0, _] = PRODUCT_ID.to_le_bytes();
    [m[5], m[3], m[0], p0, p0, m[1], m[0], m[4]]
}

/// m5 m3 m0 p1 m1 m5 m0 p0, with p the product id little-endian.
fn mix_b(MacAddress(m): MacAddress) -> [u8; 8] {
    let [p0, p1] = PRODUCT_ID.to_le_bytes();
    [m[5], m[3], m[0], p1, m[1], m[5], m[0], p0]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: MacAddress = MacAddress([0xC8, 0x0F, 0x10, 0x12, 0x34, 0x56]);

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn token() -> Token {
        Token::from_bytes(&hex("000102030405060708090a0b")).unwrap()
    }

    fn login_key() -> LoginKey {
        LoginKey::derive(&token(), &hex("11223344")).unwrap()
    }

    #[test]
    fn starts_the_register_session_with_the_documented_word() {
        assert_eq!(register_session_start().to_vec(), hex("91ca85de"));
    }

    #[test]
    fn starts_the_login_session_with_the_documented_word() {
        assert_eq!(login_session_start().to_vec(), hex("01bc43cd"));
    }

    #[test]
    fn mixes_a_from_the_address_and_product_id_911() {
        assert_eq!(mix_a(ADDRESS).to_vec(), hex("5612c88f8f0fc834"));
    }

    #[test]
    fn mixes_b_from_the_address_and_product_id_911() {
        assert_eq!(mix_b(ADDRESS).to_vec(), hex("5612c8030f56c88f"));
    }

    #[test]
    fn seals_the_token_with_mix_a() {
        assert_eq!(
            register_token(ADDRESS, &token()).to_vec(),
            hex("4e6546580db2c41cc7ab596f")
        );
    }

    #[test]
    fn accepts_a_register_answer_that_opens_to_the_token() {
        assert_eq!(
            check_register_answer(ADDRESS, &token(), &hex("afa4b60581041ab384b53611")),
            Ok(())
        );
    }

    #[test]
    fn rejects_a_register_answer_that_opens_to_another_token() {
        assert_eq!(
            check_register_answer(ADDRESS, &token(), &hex("afa4b60581041ab384b53612")),
            Err(Error::RegisterAnswerMismatch)
        );
    }

    #[test]
    fn ends_the_register_session_with_the_token_sealed_word() {
        assert_eq!(register_session_end(&token()).to_vec(), hex("f056d377"));
    }

    #[test]
    fn derives_the_login_key_from_the_first_4_tick_bytes() {
        let long_tick = LoginKey::derive(&token(), &hex("1122334455667788")).unwrap();

        assert_eq!(long_tick, login_key());
    }

    #[test]
    fn rejects_a_tick_shorter_than_4_bytes() {
        assert_eq!(
            LoginKey::derive(&token(), &hex("112233")),
            Err(Error::TickTooShort { length: 3 })
        );
    }

    #[test]
    fn proves_the_token_with_the_login_key() {
        assert_eq!(login_key().proof().to_vec(), hex("82be2e84"));
    }

    #[test]
    fn accepts_the_login_ack_word() {
        assert_eq!(login_key().check_ack(&hex("424a0b21")), Ok(()));
    }

    #[test]
    fn rejects_any_other_login_answer() {
        assert_eq!(
            login_key().check_ack(&hex("424a0b20")),
            Err(Error::LoginRejected)
        );
    }

    #[test]
    fn hides_the_login_key_when_debug_printed() {
        assert_eq!(format!("{:?}", login_key()), "LoginKey { .. }");
    }
}
