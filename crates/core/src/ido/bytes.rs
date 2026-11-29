use super::Error;
use crate::time::{LocalDate, LocalDateTime};

pub(super) fn byte_at(bytes: &[u8], offset: usize) -> Result<u8, Error> {
    array_at::<1>(bytes, offset).map(|[byte]| byte)
}

pub(super) fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, Error> {
    array_at(bytes, offset).map(u16::from_le_bytes)
}

pub(super) fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    array_at(bytes, offset).map(u32::from_le_bytes)
}

pub(super) fn array_at<const LENGTH: usize>(
    bytes: &[u8],
    offset: usize,
) -> Result<[u8; LENGTH], Error> {
    bytes
        .get(offset..offset + LENGTH)
        .and_then(|field| field.try_into().ok())
        .ok_or(Error::PayloadTooShort {
            length: bytes.len(),
            needed: offset + LENGTH,
        })
}

/// Year (u16 LE), month and day.
pub(super) fn date_at(bytes: &[u8], offset: usize) -> Result<LocalDate, Error> {
    Ok(LocalDate {
        year: u16_at(bytes, offset)?,
        month: byte_at(bytes, offset + 2)?,
        day: byte_at(bytes, offset + 3)?,
    })
}

/// A date followed by hour, minute and second.
pub(super) fn date_time_at(bytes: &[u8], offset: usize) -> Result<LocalDateTime, Error> {
    let date = date_at(bytes, offset)?;
    Ok(LocalDateTime {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: byte_at(bytes, offset + 4)?,
        minute: byte_at(bytes, offset + 5)?,
        second: byte_at(bytes, offset + 6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_little_endian_fields() {
        let bytes = [0x00, 0x34, 0x12, 0x78, 0x56];

        assert_eq!(
            (u16_at(&bytes, 1), u32_at(&bytes, 1)),
            (Ok(0x1234), Ok(0x5678_1234))
        );
    }

    #[test]
    fn reports_how_many_bytes_a_field_needs() {
        assert_eq!(
            u16_at(&[0; 5], 4),
            Err(Error::PayloadTooShort {
                length: 5,
                needed: 6
            })
        );
    }
}
