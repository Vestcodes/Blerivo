use super::Error;
use crate::crc::crc16_ccitt_false;

const CHECKSUM_LENGTH: usize = 2;

/// The transfer payload: the bytes as sent, then their CRC-16/CCITT-FALSE low byte first.
pub fn append_checksum(mut payload: Vec<u8>) -> Vec<u8> {
    let checksum = crc16_ccitt_false(&payload);
    payload.extend_from_slice(&checksum.to_le_bytes());
    payload
}

/// The bytes before a trailer that holds; it covers the bytes as sent, so check it before decrypting.
pub fn strip_checksum(payload: &[u8]) -> Result<&[u8], Error> {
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
        Ok(message)
    } else {
        Err(Error::ChecksumMismatch { declared, computed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECK_MESSAGE: &[u8] = b"123456789";

    #[test]
    fn appends_the_checksum_low_byte_first() {
        assert_eq!(
            append_checksum(CHECK_MESSAGE.to_vec()),
            [CHECK_MESSAGE, &[0xB1, 0x29]].concat()
        );
    }

    #[test]
    fn strips_a_checksum_that_holds() {
        let payload = [CHECK_MESSAGE, &[0xB1, 0x29]].concat();

        assert_eq!(strip_checksum(&payload), Ok(CHECK_MESSAGE));
    }

    #[test]
    fn rejects_a_payload_whose_checksum_differs() {
        let payload = [CHECK_MESSAGE, &[0xB1, 0x2A]].concat();

        assert_eq!(
            strip_checksum(&payload),
            Err(Error::ChecksumMismatch {
                declared: 0x2AB1,
                computed: 0x29B1
            })
        );
    }

    #[test]
    fn rejects_a_payload_shorter_than_its_checksum() {
        assert_eq!(
            strip_checksum(&[0xB1]),
            Err(Error::PayloadTooShort { length: 1 })
        );
    }
}
