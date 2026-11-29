use std::fmt;

use aes::Aes128;
use aes::cipher::{KeyIvInit, StreamCipher};
use p256::{PublicKey, Sec1Point, SecretKey};

use super::{Error, Format, Protection, SealedMessage};
use crate::session::SavedState;

type Aes128Ctr = ctr::Ctr128BE<Aes128>;

const KEY_LENGTH: usize = 16;
const IV_LENGTH: usize = 16;
const TOKEN_LENGTH: usize = KEY_LENGTH + IV_LENGTH;
const SAVED_STATE_VERSION: u8 = 1;
const SECRET_LENGTH: usize = 32;
const PUBLIC_KEY_LENGTH: usize = 64;
const SEC1_UNCOMPRESSED_TAG: u8 = 0x04;

/// The AES-128 key and CTR IV one bind derives; the vendor app keeps `key || iv` as the watch token.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingKey {
    key: [u8; KEY_LENGTH],
    iv: [u8; IV_LENGTH],
}

impl PairingKey {
    /// A stored watch token, refused unless it is 32 bytes, as the vendor app does.
    pub fn from_token(token: &[u8]) -> Result<Self, Error> {
        let token: &[u8; TOKEN_LENGTH] = token.try_into().map_err(|_| Error::TokenLength {
            length: token.len(),
        })?;
        let (key, iv) = token.split_at(KEY_LENGTH);
        Ok(PairingKey {
            key: key.try_into().expect("a token starts with 16 key bytes"),
            iv: iv.try_into().expect("a token ends with 16 IV bytes"),
        })
    }

    /// The version byte, then the 32-byte token.
    pub fn to_saved_state(&self) -> SavedState {
        let mut bytes = vec![SAVED_STATE_VERSION];
        bytes.extend_from_slice(&self.token());
        SavedState(bytes)
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        match state.0.split_first() {
            Some((&SAVED_STATE_VERSION, token)) => {
                PairingKey::from_token(token).map_err(|_| Error::InvalidSavedState)
            }
            _ => Err(Error::InvalidSavedState),
        }
    }

    pub fn token(&self) -> [u8; TOKEN_LENGTH] {
        let mut token = [0; TOKEN_LENGTH];
        token[..KEY_LENGTH].copy_from_slice(&self.key);
        token[KEY_LENGTH..].copy_from_slice(&self.iv);
        token
    }

    /// AES-128-CTR restarted at the IV for every message, so it encrypts and decrypts alike.
    pub fn apply(&self, bytes: &mut [u8]) {
        Aes128Ctr::new(&self.key.into(), &self.iv.into()).apply_keystream(bytes);
    }
}

impl fmt::Debug for PairingKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("PairingKey").finish_non_exhaustive()
    }
}

/// Format AES: everything after the bind except token verification.
impl Protection for PairingKey {
    fn format(&self) -> Format {
        Format::Aes
    }

    fn protect(&self, message: &mut [u8]) {
        self.apply(message);
    }
}

impl SealedMessage {
    /// The Msg bytes of an OPEN or AES transfer, after the checksum holds.
    pub fn message(&self, key: &PairingKey) -> Result<Vec<u8>, Error> {
        match self.format {
            Format::Aes => self.unseal(key),
            _ => self.plain_message(),
        }
    }
}

/// The phone's P-256 key for one bind, from a secret scalar the caller draws at random.
pub struct AppKeyPair {
    secret: SecretKey,
}

impl AppKeyPair {
    /// Refuses zero and scalars at or above the group order.
    pub fn from_secret(secret: &[u8; SECRET_LENGTH]) -> Result<Self, Error> {
        SecretKey::from_slice(secret)
            .map(|secret| AppKeyPair { secret })
            .map_err(|_| Error::InvalidSecretKey)
    }

    /// `X || Y`, 32 bytes each, big-endian, without the SEC1 `04` prefix.
    pub fn public_key(&self) -> [u8; PUBLIC_KEY_LENGTH] {
        let point = Sec1Point::from(self.secret.public_key());
        let (_tag, coordinates) = point
            .as_bytes()
            .split_first()
            .expect("an uncompressed point starts with its tag");
        coordinates
            .try_into()
            .expect("an uncompressed P-256 point has 64 coordinate bytes")
    }

    /// ECDH with the watch's `X || Y`: the shared secret's bytes 0 to 15 are the key, 16 to 31 the IV.
    pub fn pairing_key(&self, device_public_key: &[u8]) -> Result<PairingKey, Error> {
        let device_key = device_public_key_point(device_public_key)?;
        let shared = self.secret.diffie_hellman(&device_key);
        PairingKey::from_token(shared.raw_secret_bytes())
    }
}

impl fmt::Debug for AppKeyPair {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("AppKeyPair").finish_non_exhaustive()
    }
}

fn device_public_key_point(coordinates: &[u8]) -> Result<PublicKey, Error> {
    let invalid = Error::InvalidPublicKey {
        length: coordinates.len(),
    };
    if coordinates.len() != PUBLIC_KEY_LENGTH {
        return Err(invalid);
    }
    let sec1 = [&[SEC1_UNCOMPRESSED_TAG][..], coordinates].concat();
    PublicKey::from_sec1_bytes(&sec1).map_err(|_| invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_the_pairing_key_it_saved() {
        let key = PairingKey::from_token(&[0x5A; 32]);

        assert_eq!(
            key.map(
                |key| PairingKey::from_saved_state(&key.to_saved_state()).map(|key| key.token())
            ),
            Ok(Ok([0x5A; 32]))
        );
    }

    #[test]
    fn rejects_a_saved_key_of_another_version() {
        let mut state = vec![0x02];
        state.extend_from_slice(&[0x5A; 32]);

        assert!(matches!(
            PairingKey::from_saved_state(&SavedState(state)),
            Err(Error::InvalidSavedState)
        ));
    }
    use crate::noise_wear::seal;

    const NIST_KEY: &str = "2b7e151628aed2a6abf7158809cf4f3c";
    const NIST_COUNTER: &str = "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff";
    const RFC_5903_INITIATOR_SECRET: &str =
        "c88f01f510d9ac3f70a292daa2316de544e9aab8afe84049c62a9c57862d1433";
    const RFC_5903_INITIATOR_PUBLIC: &str = concat!(
        "dad0b65394221cf9b051e1feca5787d098dfe637fc90b9ef945d0c3772581180",
        "5271a0461cdb8252d61f1c456fa3e59ab1f45b33accf5f58389e0577b8990bb3"
    );
    const RFC_5903_RESPONDER_PUBLIC: &str = concat!(
        "d12dfb5289c8d4f81208b70270398c342296970a0bccb74c736fc7554494bf63",
        "56fbf3ca366cc23e8157854c13c58d6aac23f046ada30f8353e74f33039872ab"
    );
    const RFC_5903_SHARED_X: &str =
        "d6840f6b42f6edafd13116e0e12565202fef8e9ece7dce03812464d04b9442de";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn nist_key() -> PairingKey {
        PairingKey::from_token(&hex(&format!("{NIST_KEY}{NIST_COUNTER}"))).unwrap()
    }

    fn initiator() -> AppKeyPair {
        let secret = hex(RFC_5903_INITIATOR_SECRET).try_into().unwrap();
        AppKeyPair::from_secret(&secret).unwrap()
    }

    #[test]
    fn encrypts_the_nist_sp_800_38a_ctr_aes128_blocks() {
        let mut bytes = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
        nist_key().apply(&mut bytes);

        assert_eq!(
            bytes,
            hex("874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdff")
        );
    }

    #[test]
    fn carries_the_counter_across_all_128_bits() {
        let token = hex(&format!("{NIST_KEY}0000000000000000ffffffffffffffff"));
        let mut bytes = vec![0; 32];
        PairingKey::from_token(&token).unwrap().apply(&mut bytes);

        assert_eq!(bytes[16..], hex("dc0a3bc38609c26f6f2a63a39cf7ee93"));
    }

    #[test]
    fn refuses_a_token_that_is_not_32_bytes() {
        assert_eq!(
            PairingKey::from_token(&[0; 31]),
            Err(Error::TokenLength { length: 31 })
        );
    }

    #[test]
    fn hides_the_key_when_debug_printed() {
        assert_eq!(format!("{:?}", nist_key()), "PairingKey { .. }");
    }

    #[test]
    fn decrypts_an_aes_transfer_with_the_pairing_key() {
        let message = SealedMessage {
            format: Format::Aes,
            payload: seal(&nist_key(), b"health"),
        };

        assert_eq!(message.message(&nist_key()), Ok(b"health".to_vec()));
    }

    #[test]
    fn reads_an_open_transfer_even_with_a_pairing_key() {
        let message = SealedMessage {
            format: Format::Open,
            payload: seal(&crate::noise_wear::Plain, b"status"),
        };

        assert_eq!(message.message(&nist_key()), Ok(b"status".to_vec()));
    }

    #[test]
    fn derives_the_rfc_5903_initiator_public_key() {
        assert_eq!(
            initiator().public_key().to_vec(),
            hex(RFC_5903_INITIATOR_PUBLIC)
        );
    }

    #[test]
    fn splits_the_rfc_5903_shared_secret_into_key_and_iv() {
        let pairing = initiator().pairing_key(&hex(RFC_5903_RESPONDER_PUBLIC));

        assert_eq!(
            pairing.map(|key| key.token().to_vec()),
            Ok(hex(RFC_5903_SHARED_X))
        );
    }

    #[test]
    fn refuses_a_zero_secret_scalar() {
        assert_eq!(
            AppKeyPair::from_secret(&[0; 32]).map(|_| ()),
            Err(Error::InvalidSecretKey)
        );
    }

    #[test]
    fn refuses_a_device_key_that_is_not_x_and_y() {
        let compressed = hex(&RFC_5903_RESPONDER_PUBLIC[..66]);

        assert_eq!(
            initiator().pairing_key(&compressed),
            Err(Error::InvalidPublicKey { length: 33 })
        );
    }

    #[test]
    fn refuses_a_device_key_off_the_curve() {
        let mut off_curve = hex(RFC_5903_RESPONDER_PUBLIC);
        off_curve[63] ^= 0x01;

        assert_eq!(
            initiator().pairing_key(&off_curve),
            Err(Error::InvalidPublicKey { length: 64 })
        );
    }
}
