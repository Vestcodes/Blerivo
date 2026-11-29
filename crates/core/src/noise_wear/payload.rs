use super::{Error, Format};
use crate::crc::crc16_ccitt_false;

const CHECKSUM_LENGTH: usize = 2;

/// How a Msg travels: the cmd packet's format and what it does to the Msg bytes.
pub trait Protection {
    fn format(&self) -> Format;
    fn protect(&self, message: &mut [u8]);
}

/// Format OPEN: device status, the bind messages and token verification go as plaintext.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plain;

impl Protection for Plain {
    fn format(&self) -> Format {
        Format::Open
    }

    fn protect(&self, _message: &mut [u8]) {}
}

/// The transfer payload: the protected Msg bytes, then their CRC-16/CCITT-FALSE low byte first.
pub fn seal(protection: &impl Protection, message: &[u8]) -> Vec<u8> {
    let mut payload = message.to_vec();
    protection.protect(&mut payload);
    let checksum = crc16_ccitt_false(&payload);
    payload.extend_from_slice(&checksum.to_le_bytes());
    payload
}

/// The joined data packets of one transfer, with the format its cmd packet announced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedMessage {
    pub format: Format,
    pub payload: Vec<u8>,
}

impl SealedMessage {
    /// The Msg bytes of an OPEN transfer, after the checksum holds.
    pub fn plain_message(&self) -> Result<Vec<u8>, Error> {
        self.unseal(&Plain)
    }

    pub(super) fn unseal(&self, protection: &impl Protection) -> Result<Vec<u8>, Error> {
        let expected = protection.format();
        if self.format != expected {
            return Err(Error::UnexpectedFormat {
                expected,
                actual: self.format,
            });
        }
        let mut message = checked_message(&self.payload)?;
        protection.protect(&mut message);
        Ok(message)
    }
}

/// The checksum covers the bytes as sent, so it is checked before decryption.
fn checked_message(payload: &[u8]) -> Result<Vec<u8>, Error> {
    let split = payload
        .len()
        .checked_sub(CHECKSUM_LENGTH)
        .ok_or(Error::PayloadTooShort {
            length: payload.len(),
        })?;
    let (message, checksum) = payload.split_at(split);
    let declared = u16::from_le_bytes([checksum[0], checksum[1]]);
    let computed = crc16_ccitt_false(message);
    if declared == computed {
        Ok(message.to_vec())
    } else {
        Err(Error::ChecksumMismatch { declared, computed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECK_MESSAGE: &[u8] = b"123456789";

    fn sealed(format: Format, payload: Vec<u8>) -> SealedMessage {
        SealedMessage { format, payload }
    }

    #[test]
    fn appends_the_checksum_low_byte_first() {
        assert_eq!(
            seal(&Plain, CHECK_MESSAGE),
            [CHECK_MESSAGE, &[0xB1, 0x29]].concat()
        );
    }

    #[test]
    fn opens_a_plain_payload_whose_checksum_holds() {
        let message = sealed(Format::Open, seal(&Plain, CHECK_MESSAGE));

        assert_eq!(message.plain_message(), Ok(CHECK_MESSAGE.to_vec()));
    }

    #[test]
    fn rejects_a_payload_whose_checksum_differs() {
        let message = sealed(Format::Open, [CHECK_MESSAGE, &[0xB1, 0x2A]].concat());

        assert_eq!(
            message.plain_message(),
            Err(Error::ChecksumMismatch {
                declared: 0x2AB1,
                computed: 0x29B1
            })
        );
    }

    #[test]
    fn rejects_a_payload_shorter_than_its_checksum() {
        let message = sealed(Format::Open, vec![0xB1]);

        assert_eq!(
            message.plain_message(),
            Err(Error::PayloadTooShort { length: 1 })
        );
    }

    #[test]
    fn refuses_to_read_an_encrypted_transfer_as_plain() {
        let message = sealed(Format::Aes, seal(&Plain, CHECK_MESSAGE));

        assert_eq!(
            message.plain_message(),
            Err(Error::UnexpectedFormat {
                expected: Format::Open,
                actual: Format::Aes
            })
        );
    }
}
