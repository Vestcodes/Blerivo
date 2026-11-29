use super::Error;

pub(super) fn require_length(payload: &[u8], minimum: usize) -> Result<(), Error> {
    if payload.len() < minimum {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum,
        });
    }
    Ok(())
}

pub(super) fn whole_records<const N: usize>(bytes: &[u8]) -> Result<&[[u8; N]], Error> {
    let (records, rest) = bytes.as_chunks::<N>();
    if !rest.is_empty() {
        return Err(Error::InvalidRecordLength {
            length: bytes.len(),
            record_length: N,
        });
    }
    Ok(records)
}

pub(super) fn u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

pub(super) fn u24_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], 0])
}

pub(super) fn u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_payload_below_the_minimum() {
        assert_eq!(
            require_length(&[1, 2], 3),
            Err(Error::PayloadTooShort {
                length: 2,
                minimum: 3
            })
        );
    }

    #[test]
    fn splits_bytes_into_whole_records() {
        assert_eq!(whole_records::<2>(&[1, 2, 3, 4]), Ok(&[[1, 2], [3, 4]][..]));
    }

    #[test]
    fn rejects_bytes_that_split_a_record() {
        assert_eq!(
            whole_records::<2>(&[1, 2, 3]),
            Err(Error::InvalidRecordLength {
                length: 3,
                record_length: 2
            })
        );
    }

    #[test]
    fn reads_two_bytes_little_endian() {
        assert_eq!(u16_le(&[0xFF, 0x01, 0x02], 1), 0x0201);
    }

    #[test]
    fn reads_three_bytes_little_endian() {
        assert_eq!(u24_le(&[0xFF, 0x01, 0x02, 0x03], 1), 0x0003_0201);
    }

    #[test]
    fn reads_four_bytes_little_endian() {
        assert_eq!(u32_le(&[0xFF, 0x01, 0x02, 0x03, 0x04], 1), 0x0403_0201);
    }
}
