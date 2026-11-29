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

/// A u32 byte count; one beyond `usize` saturates so the read that follows reports the shortfall.
pub(super) fn size_at(bytes: &[u8], offset: usize) -> Result<usize, Error> {
    u32_at(bytes, offset).map(|size| usize::try_from(size).unwrap_or(usize::MAX))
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

/// `length` bytes from `offset`, cut into whole items of `ITEM_LENGTH` bytes.
pub(super) fn items_at<const ITEM_LENGTH: usize>(
    bytes: &[u8],
    offset: usize,
    length: usize,
) -> Result<&[[u8; ITEM_LENGTH]], Error> {
    if !length.is_multiple_of(ITEM_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length,
            record_length: ITEM_LENGTH,
        });
    }
    let end = offset.saturating_add(length);
    let items = bytes.get(offset..end).ok_or(Error::PayloadTooShort {
        length: bytes.len(),
        needed: end,
    })?;
    Ok(items.as_chunks::<ITEM_LENGTH>().0)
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

    #[test]
    fn cuts_items_from_an_offset() {
        assert_eq!(
            items_at::<2>(&[9, 1, 2, 3, 4], 1, 4),
            Ok(&[[1, 2], [3, 4]][..])
        );
    }

    #[test]
    fn rejects_a_length_that_splits_an_item() {
        assert_eq!(
            items_at::<2>(&[0; 5], 0, 3),
            Err(Error::InvalidRecordLength {
                length: 3,
                record_length: 2
            })
        );
    }

    #[test]
    fn rejects_items_beyond_the_bytes() {
        assert_eq!(
            items_at::<2>(&[0; 5], 1, 6),
            Err(Error::PayloadTooShort {
                length: 5,
                needed: 7
            })
        );
    }
}
