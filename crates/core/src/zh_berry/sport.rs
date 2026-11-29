use super::Error;
use super::history::SportRecordId;
use crate::time::{UnixSeconds, UtcOffset};

pub(super) const SPORT_ID_LENGTH: usize = 7;
const TIME_ZONE_OFFSET: usize = 4;
const VERSION_TYPE_OFFSET: usize = 5;
const TYPE_DATA_TYPE_OFFSET: usize = 6;
const VERSION_MASK: u8 = 0b0000_1111;
const TYPE_MIDDLE_SHIFT: u8 = 4;
const TYPE_MIDDLE_MASK: u8 = 0b0111;
const TYPE_MIDDLE_POSITION: u16 = 5;
const TYPE_TOP_BIT: u8 = 0b1000_0000;
const TYPE_TOP_VALUE: u16 = 256;
const TYPE_LOW_SHIFT: u8 = 2;
const TYPE_LOW_MASK: u8 = 0b0001_1111;
const DATA_TYPE_MASK: u8 = 0b0000_0011;
const MINUTES_PER_QUARTER_HOUR: i16 = 15;
const EVENTS: u8 = 0;
const SUMMARY: u8 = 1;
const GPS_TRACK: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SportDataType {
    Events,
    Summary,
    GpsTrack,
    Other(u8),
}

impl From<u8> for SportDataType {
    fn from(code: u8) -> Self {
        match code {
            EVENTS => SportDataType::Events,
            SUMMARY => SportDataType::Summary,
            GPS_TRACK => SportDataType::GpsTrack,
            other => SportDataType::Other(other),
        }
    }
}

/// `[start u32 LE][offset in quarter hours, i8][version, type][type, data type]`; `sport_type` stays raw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SportId {
    pub started_at: UnixSeconds,
    pub utc_offset: UtcOffset,
    pub sport_type: u16,
    pub version: u8,
    pub data_type: SportDataType,
}

impl SportId {
    pub(super) fn from_bytes(bytes: [u8; SPORT_ID_LENGTH]) -> Self {
        let [first, second, third, fourth, ..] = bytes;
        let quarter_hours = i16::from(i8::from_le_bytes([bytes[TIME_ZONE_OFFSET]]));
        let version_type = bytes[VERSION_TYPE_OFFSET];
        let type_data_type = bytes[TYPE_DATA_TYPE_OFFSET];
        SportId {
            started_at: UnixSeconds(u32::from_le_bytes([first, second, third, fourth])),
            utc_offset: UtcOffset {
                minutes: quarter_hours * MINUTES_PER_QUARTER_HOUR,
            },
            sport_type: sport_type(version_type, type_data_type),
            version: version_type & VERSION_MASK,
            data_type: SportDataType::from(type_data_type & DATA_TYPE_MASK),
        }
    }
}

/// Bits 0-4 come from the last byte, 5-7 from bits 4-6 of the one before, whose bit 7 adds 256.
fn sport_type(version_type: u8, type_data_type: u8) -> u16 {
    let low = u16::from((type_data_type >> TYPE_LOW_SHIFT) & TYPE_LOW_MASK);
    let middle = u16::from((version_type >> TYPE_MIDDLE_SHIFT) & TYPE_MIDDLE_MASK);
    let top = if version_type & TYPE_TOP_BIT == 0 {
        0
    } else {
        TYPE_TOP_VALUE
    };
    top + (middle << TYPE_MIDDLE_POSITION) + low
}

/// A workout; the Berry facts give no body layouts, so the body stays raw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SportRecord {
    pub id: SportId,
    pub body: Vec<u8>,
}

/// Cuts the sport file by the listed lengths, in file order; each record opens with its own id.
pub fn split_sport_file(file: &[u8], ids: &[SportRecordId]) -> Result<Vec<SportRecord>, Error> {
    let mut rest = file;
    let mut records = Vec::with_capacity(ids.len());
    for id in ids {
        let length = id.length as usize;
        let (record, after) = rest.split_at_checked(length).ok_or(Error::TooShort {
            what: "sport file",
            length: rest.len(),
            minimum: length,
        })?;
        records.push(sport_record(record)?);
        rest = after;
    }
    Ok(records)
}

fn sport_record(record: &[u8]) -> Result<SportRecord, Error> {
    let (id, body) = record
        .split_first_chunk::<SPORT_ID_LENGTH>()
        .ok_or(Error::TooShort {
            what: "sport record",
            length: record.len(),
            minimum: SPORT_ID_LENGTH,
        })?;
    Ok(SportRecord {
        id: SportId::from_bytes(*id),
        body: body.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zh_berry::decode_sport_id_list;

    const SPORT_LIST_REPLY: [u8; 34] = [
        0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72, 0x1B, 0xDA, 0x03, 0x18, 0x12, 0x16, 0x0A, 0x0E, 0x28,
        0x8E, 0x0B, 0x6B, 0x16, 0xB2, 0x55, 0x38, 0x9C, 0x0B, 0x6B, 0xEC, 0x01, 0x14, 0x12, 0x04,
        0x08, 0x0A, 0x08, 0x09,
    ];

    const SPORT_FILE: [u8; 19] = [
        0x28, 0x8E, 0x0B, 0x6B, 0x16, 0xB2, 0x55, 0xAA, 0xBB, 0xCC, 0x38, 0x9C, 0x0B, 0x6B, 0xEC,
        0x01, 0x14, 0xDD, 0xEE,
    ];

    #[test]
    fn reads_a_negative_offset_and_a_type_without_its_high_bits() {
        assert_eq!(
            SportId::from_bytes([0x38, 0x9C, 0x0B, 0x6B, 0xEC, 0x01, 0x14]),
            SportId {
                started_at: UnixSeconds(1_795_923_000),
                utc_offset: UtcOffset { minutes: -300 },
                sport_type: 5,
                version: 1,
                data_type: SportDataType::Events,
            }
        );
    }

    #[test]
    fn maps_every_sport_data_type() {
        let types: Vec<_> = (0..=3).map(SportDataType::from).collect();

        assert_eq!(
            types,
            vec![
                SportDataType::Events,
                SportDataType::Summary,
                SportDataType::GpsTrack,
                SportDataType::Other(3)
            ]
        );
    }

    #[test]
    fn cuts_the_sport_file_into_records_by_length() {
        let ids = decode_sport_id_list(&SPORT_LIST_REPLY).unwrap();
        let bodies = split_sport_file(&SPORT_FILE, &ids).map(|records| {
            records
                .into_iter()
                .map(|record| record.body)
                .collect::<Vec<_>>()
        });

        assert_eq!(bodies, Ok(vec![vec![0xAA, 0xBB, 0xCC], vec![0xDD, 0xEE]]));
    }

    #[test]
    fn rejects_a_sport_file_shorter_than_its_records() {
        let ids = decode_sport_id_list(&SPORT_LIST_REPLY).unwrap();

        assert_eq!(
            split_sport_file(&SPORT_FILE[..18], &ids),
            Err(Error::TooShort {
                what: "sport file",
                length: 8,
                minimum: 9
            })
        );
    }

    #[test]
    fn rejects_a_record_shorter_than_its_id() {
        assert_eq!(
            sport_record(&[0; 6]),
            Err(Error::TooShort {
                what: "sport record",
                length: 6,
                minimum: 7
            })
        );
    }
}
