use std::fmt;

use rc4::{KeyInit, Rc4, StreamCipher};

use super::Error;
use crate::ryeex_family::{append_checksum, strip_checksum};

pub(super) const TOKEN_LENGTH: usize = 12;

/// Plain RC4, no bytes dropped, with a fresh state per call, so it encrypts and decrypts alike.
pub(super) fn rc4(key: &[u8], bytes: &mut [u8]) {
    Rc4::new_from_slice(key)
        .expect("every Ryeex key has 8 or 12 bytes")
        .apply_keystream(bytes);
}

/// The 12 bytes the app draws at bind; the RC4 key of every 0xAA00 message in both directions.
#[derive(Clone, PartialEq, Eq)]
pub struct Token([u8; TOKEN_LENGTH]);

impl Token {
    /// A stored token, refused unless it is 12 bytes; the vendor app keeps it as Base64.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        bytes.try_into().map(Token).map_err(|_| Error::TokenLength {
            length: bytes.len(),
        })
    }

    pub fn bytes(&self) -> [u8; TOKEN_LENGTH] {
        self.0
    }

    /// The RC4 channel's payload: the RbpMsg encrypted, then the checksum of the ciphertext.
    pub fn seal(&self, message: &[u8]) -> Vec<u8> {
        let mut encrypted = message.to_vec();
        self.apply(&mut encrypted);
        append_checksum(encrypted)
    }

    /// The RbpMsg of an RC4 channel payload, after its checksum holds.
    pub fn unseal(&self, payload: &[u8]) -> Result<Vec<u8>, Error> {
        let mut message = strip_checksum(payload)?.to_vec();
        self.apply(&mut message);
        Ok(message)
    }

    pub(super) fn apply(&self, bytes: &mut [u8]) {
        rc4(&self.0, bytes);
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Token").finish_non_exhaustive()
    }
}

/// The OPEN channel's payload: the RbpMsg as is, then its checksum.
pub fn seal_open(message: &[u8]) -> Vec<u8> {
    append_checksum(message.to_vec())
}

/// The RbpMsg of an OPEN channel payload, after its checksum holds.
pub fn unseal_open(payload: &[u8]) -> Result<Vec<u8>, Error> {
    Ok(strip_checksum(payload)?.to_vec())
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

    fn keystream(key: &str) -> Vec<u8> {
        let mut bytes = vec![0; 32];
        rc4(&hex(key), &mut bytes);
        bytes
    }

    fn token() -> Token {
        Token::from_bytes(&hex("000102030405060708090a0b")).unwrap()
    }

    #[test]
    fn matches_the_rfc_6229_keystream_for_a_40_bit_key() {
        assert_eq!(
            keystream("0102030405"),
            hex("b2396305f03dc027ccc3524a0a1118a86982944f18fc82d589c403a47a0d0919")
        );
    }

    #[test]
    fn matches_the_rfc_6229_keystream_for_a_64_bit_key() {
        assert_eq!(
            keystream("0102030405060708"),
            hex("97ab8a1bf0afb96132f2f67258da15a88263efdb45c4a18684ef87e6b19e5b09")
        );
    }

    #[test]
    fn matches_the_rfc_6229_keystream_for_a_128_bit_key() {
        assert_eq!(
            keystream("0102030405060708090a0b0c0d0e0f10"),
            hex("9ac7cc9a609d1ef7b2932899cde41b975248c4959014126a6e8a84f11d1a9e1c")
        );
    }

    #[test]
    fn refuses_a_token_that_is_not_12_bytes() {
        assert_eq!(
            Token::from_bytes(&[0; 16]),
            Err(Error::TokenLength { length: 16 })
        );
    }

    #[test]
    fn hides_the_token_when_debug_printed() {
        assert_eq!(format!("{:?}", token()), "Token { .. }");
    }

    #[test]
    fn checksums_the_ciphertext_of_an_rc4_message() {
        assert_eq!(token().seal(b"health"), hex("0b98e6e164f65095"));
    }

    #[test]
    fn restarts_the_keystream_for_every_message() {
        let key = token();
        key.seal(b"first");

        assert_eq!(key.unseal(&hex("0b98e6e164f65095")), Ok(b"health".to_vec()));
    }

    #[test]
    fn checks_the_checksum_before_decrypting() {
        assert_eq!(
            token().unseal(&hex("0b98e6e164f65096")),
            Err(Error::ChecksumMismatch {
                declared: 0x9650,
                computed: 0x9550
            })
        );
    }

    #[test]
    fn leaves_an_open_message_in_plaintext() {
        assert_eq!(seal_open(b"123456789"), hex("313233343536373839b129"));
    }

    #[test]
    fn opens_a_plain_payload_whose_checksum_holds() {
        assert_eq!(
            unseal_open(&hex("313233343536373839b129")),
            Ok(b"123456789".to_vec())
        );
    }
}
