use super::commands::{inquiry, request};
use super::fields::{OPERATE_FIELD, SET, optional_number, required_number};
use super::{CommandId, Error, Sequence};
use crate::protobuf::{
    Field, WireValue, decode_fields, encode_bytes_field, encode_varint_field, find_varint,
};

pub const HEALTH: CommandId = CommandId { cmd: 14, key: 0 };
pub const HEALTH_SYNC: CommandId = CommandId { cmd: 14, key: 1 };

const SIZE_ITEM_FIELD: u32 = 2;
const ITEM_TYPE_FIELD: u32 = 1;
const ITEM_OFFSET_FIELD: u32 = 2;
const TOTAL_SIZE_FIELD: u32 = 2;
const ERROR_CODE_FIELD: u32 = 3;
const SYNC_OPERATE_FIELD: u32 = 1;
const SYNC_TYPE_FIELD: u32 = 2;
const DATA_OFFSET_FIELD: u32 = 3;
const DATA_SIZE_FIELD: u32 = 4;
const HAS_MORE_FIELD: u32 = 5;
const START_SYNC: u64 = 0;
const END_SYNC: u64 = 1;
const RECORD_ENVELOPE_LENGTH: usize = 6;
const SUPPORT_FLAGS: [(u32, SyncType); 18] = [
    (2, SyncType::HeartRate),
    (3, SyncType::Stress),
    (4, SyncType::Spo2),
    (5, SyncType::Sleep),
    (6, SyncType::Workout),
    (7, SyncType::Activity),
    (8, SyncType::Swimming),
    (9, SyncType::Hrv),
    (10, SyncType::Noise),
    (11, SyncType::BodyEnergy),
    (12, SyncType::RespiratoryRate),
    (13, SyncType::BodyTemperature),
    (14, SyncType::PspSleep),
    (15, SyncType::AtrialFibrillation),
    (16, SyncType::CoreTemperature),
    (17, SyncType::SecondSpo2),
    (18, SyncType::ActivityLevel),
    (19, SyncType::EdaStress),
];

/// A history the watch keeps and sends in sync chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncType {
    HeartRate = 0,
    Stress = 1,
    Spo2 = 2,
    Sleep = 3,
    Workout = 4,
    Activity = 5,
    Swimming = 6,
    Hrv = 7,
    Noise = 8,
    BodyEnergy = 9,
    RespiratoryRate = 10,
    BodyTemperature = 11,
    PspSleep = 12,
    AtrialFibrillation = 13,
    PpgAtrialFibrillation = 14,
    CoreTemperature = 15,
    SecondSpo2 = 16,
    ActivityLevel = 17,
    EdaStress = 18,
}

impl TryFrom<u64> for SyncType {
    type Error = Error;

    fn try_from(code: u64) -> Result<Self, Error> {
        SUPPORT_FLAGS
            .iter()
            .map(|(_, sync_type)| *sync_type)
            .chain([SyncType::PpgAtrialFibrillation])
            .find(|sync_type| *sync_type as u64 == code)
            .ok_or(Error::UnknownSyncType { code })
    }
}

/// Where the last sync of one history stopped; the watch counts what is still to send from there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncOffset {
    pub sync_type: SyncType,
    pub data_offset: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingSize {
    pub total_bytes: u32,
    pub error_code: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKey {
    Head,
    Items,
    LowHeartRate,
    Other(u8),
}

impl From<u8> for RecordKey {
    fn from(code: u8) -> Self {
        match code {
            1 => RecordKey::Head,
            2 => RecordKey::Items,
            3 => RecordKey::LowHeartRate,
            other => RecordKey::Other(other),
        }
    }
}

/// One binary history record; `data` starts after the 6-byte envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub key: RecordKey,
    pub index: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncChunk {
    pub sync_type: SyncType,
    pub data_offset: u32,
    pub data_size: u32,
    pub has_more: bool,
    pub records: Vec<Record>,
}

pub fn health_support_request(sequence: Sequence) -> Vec<u8> {
    inquiry(sequence, HEALTH)
}

/// Each support flag is named after the history it marks.
pub fn decode_health_support(payload: &[u8]) -> Result<Vec<SyncType>, Error> {
    let fields = decode_fields(payload)?;
    Ok(SUPPORT_FLAGS
        .iter()
        .filter(|(number, _)| find_varint(&fields, *number).is_some_and(|flag| flag != 0))
        .map(|(_, sync_type)| *sync_type)
        .collect())
}

pub fn pending_size_request(sequence: Sequence, offsets: &[SyncOffset]) -> Vec<u8> {
    let mut body = Vec::new();
    encode_varint_field(OPERATE_FIELD, SET, &mut body);
    for offset in offsets {
        let mut item = Vec::new();
        encode_varint_field(ITEM_TYPE_FIELD, offset.sync_type as u64, &mut item);
        encode_varint_field(ITEM_OFFSET_FIELD, u64::from(offset.data_offset), &mut item);
        encode_bytes_field(SIZE_ITEM_FIELD, &item, &mut body);
    }
    request(sequence, HEALTH, &body)
}

pub fn decode_pending_size(payload: &[u8]) -> Result<PendingSize, Error> {
    let fields = decode_fields(payload)?;
    Ok(PendingSize {
        total_bytes: required_number(&fields, TOTAL_SIZE_FIELD)?,
        error_code: optional_number(&fields, ERROR_CODE_FIELD)?,
    })
}

pub fn sync_start_request(sequence: Sequence, from: SyncOffset) -> Vec<u8> {
    sync_head(sequence, START_SYNC, from)
}

pub fn sync_end_request(sequence: Sequence, at: SyncOffset) -> Vec<u8> {
    sync_head(sequence, END_SYNC, at)
}

fn sync_head(sequence: Sequence, operate: u64, offset: SyncOffset) -> Vec<u8> {
    let mut body = Vec::new();
    encode_varint_field(SYNC_OPERATE_FIELD, operate, &mut body);
    encode_varint_field(SYNC_TYPE_FIELD, offset.sync_type as u64, &mut body);
    encode_varint_field(DATA_OFFSET_FIELD, u64::from(offset.data_offset), &mut body);
    request(sequence, HEALTH_SYNC, &body)
}

/// `[head length u16 LE][head protobuf][records…]`, each record `[key][index][length u32 LE][data]`.
pub fn decode_sync_chunk(payload: &[u8]) -> Result<SyncChunk, Error> {
    let [low, high, rest @ ..] = payload else {
        return Err(Error::ChunkTooShort {
            length: payload.len(),
        });
    };
    let head_length = usize::from(u16::from_le_bytes([*low, *high]));
    if rest.len() < head_length {
        return Err(Error::ChunkTooShort {
            length: payload.len(),
        });
    }
    let (head, records) = rest.split_at(head_length);
    let head = decode_fields(head)?;
    Ok(SyncChunk {
        sync_type: SyncType::try_from(required_number::<u64>(&head, SYNC_TYPE_FIELD)?)?,
        data_offset: optional_number(&head, DATA_OFFSET_FIELD)?.unwrap_or(0),
        data_size: optional_number(&head, DATA_SIZE_FIELD)?.unwrap_or(0),
        has_more: has_more(&head),
        records: decode_records(records)?,
    })
}

fn has_more(head: &[Field<'_>]) -> bool {
    head.iter()
        .any(|field| field.number == HAS_MORE_FIELD && field.value != WireValue::Varint(0))
}

fn decode_records(mut bytes: &[u8]) -> Result<Vec<Record>, Error> {
    let mut records = Vec::new();
    while !bytes.is_empty() {
        let [key, index, l0, l1, l2, l3, rest @ ..] = bytes else {
            return Err(Error::RecordTooShort {
                length: bytes.len(),
                minimum: RECORD_ENVELOPE_LENGTH,
            });
        };
        let length = u32::from_le_bytes([*l0, *l1, *l2, *l3]) as usize;
        if rest.len() < length {
            return Err(Error::RecordTooShort {
                length: bytes.len(),
                minimum: RECORD_ENVELOPE_LENGTH + length,
            });
        }
        let (data, remaining) = rest.split_at(length);
        records.push(Record {
            key: RecordKey::from(*key),
            index: *index,
            data: data.to_vec(),
        });
        bytes = remaining;
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY_START: usize = 11;
    const ACTIVITY_FROM_300: SyncOffset = SyncOffset {
        sync_type: SyncType::Activity,
        data_offset: 300,
    };
    const HEART_RATE_CHUNK: [u8; 32] = [
        0x0A, 0x00, 0x08, 0x00, 0x10, 0x00, 0x18, 0x78, 0x20, 0x08, 0x28, 0x01, 0x02, 0x00, 0x04,
        0x00, 0x00, 0x00, 0x00, 0x48, 0x05, 0x4B, 0x03, 0x01, 0x04, 0x00, 0x00, 0x00, 0x03, 0x0F,
        0x01, 0x30,
    ];

    #[test]
    fn lists_the_histories_the_watch_supports() {
        let payload = [
            0x08, 0x01, 0x10, 0x01, 0x18, 0x00, 0x20, 0x01, 0x48, 0x01, 0x98, 0x01, 0x01,
        ];

        assert_eq!(
            decode_health_support(&payload),
            Ok(vec![
                SyncType::HeartRate,
                SyncType::Spo2,
                SyncType::Hrv,
                SyncType::EdaStress
            ])
        );
    }

    #[test]
    fn sends_the_stored_offset_of_each_history() {
        let offsets = [
            SyncOffset {
                sync_type: SyncType::HeartRate,
                data_offset: 120,
            },
            SyncOffset {
                sync_type: SyncType::Sleep,
                data_offset: 0,
            },
        ];

        assert_eq!(
            pending_size_request(Sequence::default(), &offsets)[BODY_START..],
            [
                0x08, 0x02, 0x12, 0x04, 0x08, 0x00, 0x10, 0x78, 0x12, 0x04, 0x08, 0x03, 0x10, 0x00
            ]
        );
    }

    #[test]
    fn decodes_the_pending_size() {
        assert_eq!(
            decode_pending_size(&[0x08, 0x02, 0x10, 0x80, 0x20, 0x18, 0x00]),
            Ok(PendingSize {
                total_bytes: 4_096,
                error_code: Some(0)
            })
        );
    }

    #[test]
    fn starts_and_ends_a_sync_with_its_type_and_offset() {
        let bodies = (
            sync_start_request(Sequence::default(), ACTIVITY_FROM_300)[BODY_START..].to_vec(),
            sync_end_request(Sequence::default(), ACTIVITY_FROM_300)[BODY_START..].to_vec(),
        );

        assert_eq!(
            bodies,
            (
                vec![0x08, 0x00, 0x10, 0x05, 0x18, 0xAC, 0x02],
                vec![0x08, 0x01, 0x10, 0x05, 0x18, 0xAC, 0x02]
            )
        );
    }

    #[test]
    fn sends_sync_heads_on_the_health_sync_command() {
        assert_eq!(
            sync_start_request(Sequence::default(), ACTIVITY_FROM_300)[4..6],
            [0x01, 0x0E]
        );
    }

    #[test]
    fn splits_a_sync_chunk_into_its_head_and_records() {
        assert_eq!(
            decode_sync_chunk(&HEART_RATE_CHUNK),
            Ok(SyncChunk {
                sync_type: SyncType::HeartRate,
                data_offset: 120,
                data_size: 8,
                has_more: true,
                records: vec![
                    Record {
                        key: RecordKey::Items,
                        index: 0,
                        data: vec![0x00, 0x48, 0x05, 0x4B]
                    },
                    Record {
                        key: RecordKey::LowHeartRate,
                        index: 1,
                        data: vec![0x03, 0x0F, 0x01, 0x30]
                    },
                ]
            })
        );
    }

    #[test]
    fn rejects_a_record_cut_inside_its_data() {
        assert_eq!(
            decode_sync_chunk(&HEART_RATE_CHUNK[..31]),
            Err(Error::RecordTooShort {
                length: 9,
                minimum: 10
            })
        );
    }

    #[test]
    fn rejects_a_record_cut_inside_its_envelope() {
        assert_eq!(
            decode_sync_chunk(&HEART_RATE_CHUNK[..17]),
            Err(Error::RecordTooShort {
                length: 5,
                minimum: 6
            })
        );
    }

    #[test]
    fn rejects_a_chunk_shorter_than_its_head() {
        assert_eq!(
            decode_sync_chunk(&HEART_RATE_CHUNK[..8]),
            Err(Error::ChunkTooShort { length: 8 })
        );
    }

    #[test]
    fn rejects_a_chunk_without_its_head_length() {
        assert_eq!(
            decode_sync_chunk(&[0x0A]),
            Err(Error::ChunkTooShort { length: 1 })
        );
    }

    #[test]
    fn rejects_an_unknown_sync_type() {
        assert_eq!(
            decode_sync_chunk(&[0x02, 0x00, 0x10, 0x13]),
            Err(Error::UnknownSyncType { code: 19 })
        );
    }

    #[test]
    fn maps_the_record_keys() {
        let keys = [1, 2, 3, 4].map(RecordKey::from);

        assert_eq!(
            keys,
            [
                RecordKey::Head,
                RecordKey::Items,
                RecordKey::LowHeartRate,
                RecordKey::Other(4)
            ]
        );
    }

    #[test]
    fn knows_the_ppg_sync_type_that_has_no_support_flag() {
        assert_eq!(SyncType::try_from(14), Ok(SyncType::PpgAtrialFibrillation));
    }
}
