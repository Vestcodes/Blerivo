use super::Error;
use super::sewear::{command, nested, reply_fields};
use crate::protobuf::{
    Field, decode_fields, encode_bytes_field, find_all_bytes, find_bytes, find_varint,
};
use crate::time::LocalDateTime;

const GET_FITNESS_ID_LIST: u64 = 0x70;
const REQUEST_FITNESS_RECORD: u64 = 0x71;
const CONFIRM_FITNESS_RECORD: u64 = 0x73;
const FITNESS_FIELD: u32 = 9;
const FITNESS_TYPE_ID_FIELD: u32 = 1;
const TYPE_ID_LIST_FIELD: u32 = 2;
const LIST_ENTRY_FIELD: u32 = 1;
const TIME_FIELD: u32 = 1;
const FUNCTION_TYPE_FIELD: u32 = 2;
const YEAR_FIELD: u32 = 1;
const MONTH_FIELD: u32 = 2;
const DAY_FIELD: u32 = 3;
const HOUR_FIELD: u32 = 4;
const MINUTE_FIELD: u32 = 5;
const SECOND_FIELD: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitnessKind {
    Daily,
    Sleep,
    ContinuousHeartRate,
    Other(u64),
}

impl From<u64> for FitnessKind {
    fn from(code: u64) -> Self {
        match code {
            0 => FitnessKind::Daily,
            1 => FitnessKind::Sleep,
            2 => FitnessKind::ContinuousHeartRate,
            other => FitnessKind::Other(other),
        }
    }
}

/// One stored record; the watch expects its id echoed back byte for byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FitnessRecordId {
    pub kind: FitnessKind,
    pub recorded_at: LocalDateTime,
    encoded: Vec<u8>,
}

/// Starts a history sync: the reply lists every record the watch holds.
pub fn fitness_id_list_command() -> Vec<u8> {
    command(GET_FITNESS_ID_LIST)
}

/// A watch with nothing stored may omit the list, which reads as no records.
pub fn decode_fitness_id_list(sewear: &[u8]) -> Result<Vec<FitnessRecordId>, Error> {
    let fields = reply_fields(sewear, GET_FITNESS_ID_LIST)?;
    let Some(fitness) = find_bytes(&fields, FITNESS_FIELD) else {
        return Ok(Vec::new());
    };
    let fitness = decode_fields(fitness)?;
    let Some(list) = find_bytes(&fitness, TYPE_ID_LIST_FIELD) else {
        return Ok(Vec::new());
    };
    find_all_bytes(&decode_fields(list)?, LIST_ENTRY_FIELD)
        .into_iter()
        .map(record_id)
        .collect()
}

pub fn request_fitness_record_command(id: &FitnessRecordId) -> Vec<u8> {
    record_id_command(REQUEST_FITNESS_RECORD, id)
}

/// Sent once a record is parsed, so the watch can release it.
pub fn confirm_fitness_record_command(id: &FitnessRecordId) -> Vec<u8> {
    record_id_command(CONFIRM_FITNESS_RECORD, id)
}

fn record_id_command(command_id: u64, id: &FitnessRecordId) -> Vec<u8> {
    let mut fitness = Vec::new();
    encode_bytes_field(FITNESS_TYPE_ID_FIELD, &id.encoded, &mut fitness);
    let mut sewear = command(command_id);
    encode_bytes_field(FITNESS_FIELD, &fitness, &mut sewear);
    sewear
}

fn record_id(encoded: &[u8]) -> Result<FitnessRecordId, Error> {
    let fields = decode_fields(encoded)?;
    Ok(FitnessRecordId {
        kind: FitnessKind::from(find_varint(&fields, FUNCTION_TYPE_FIELD).unwrap_or(0)),
        recorded_at: decode_time(&nested(&fields, TIME_FIELD, "time")?)?,
        encoded: encoded.to_vec(),
    })
}

/// `SETime`: year, month, day, hour, minute and second as fields 1 to 6.
pub(super) fn decode_time(fields: &[Field<'_>]) -> Result<LocalDateTime, Error> {
    Ok(LocalDateTime {
        year: number(fields, YEAR_FIELD, "year")?,
        month: number(fields, MONTH_FIELD, "month")?,
        day: number(fields, DAY_FIELD, "day")?,
        hour: number(fields, HOUR_FIELD, "hour")?,
        minute: number(fields, MINUTE_FIELD, "minute")?,
        second: number(fields, SECOND_FIELD, "second")?,
    })
}

/// Reads an unsigned field, absent meaning zero as in proto3, into the narrower type.
pub(super) fn number<T: TryFrom<u64>>(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<T, Error> {
    let value = find_varint(fields, field_number).unwrap_or(0);
    T::try_from(value).map_err(|_| Error::ValueOutOfRange { field: name, value })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST_REPLY: [u8; 34] = [
        0x08, 0x70, 0x4A, 0x1E, 0x12, 0x1C, 0x0A, 0x0F, 0x0A, 0x0B, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1C, 0x20, 0x17, 0x28, 0x1E, 0x10, 0x01, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F,
        0x10, 0x0B, 0x18, 0x1D,
    ];

    #[test]
    fn starts_a_sync_with_command_0x70() {
        assert_eq!(fitness_id_list_command(), vec![0x08, 0x70]);
    }

    #[test]
    fn decodes_each_record_kind_and_time_in_list_order() {
        let ids = decode_fitness_id_list(&LIST_REPLY).unwrap();
        let summary: Vec<_> = ids.iter().map(|id| (id.kind, id.recorded_at)).collect();

        assert_eq!(
            summary,
            vec![
                (
                    FitnessKind::Sleep,
                    LocalDateTime {
                        year: 2026,
                        month: 11,
                        day: 28,
                        hour: 23,
                        minute: 30,
                        second: 0
                    }
                ),
                (
                    FitnessKind::Daily,
                    LocalDateTime {
                        year: 2026,
                        month: 11,
                        day: 29,
                        hour: 0,
                        minute: 0,
                        second: 0
                    }
                ),
            ]
        );
    }

    #[test]
    fn reads_a_reply_without_a_list_as_no_records() {
        assert_eq!(decode_fitness_id_list(&[0x08, 0x70]), Ok(vec![]));
    }

    #[test]
    fn requests_a_record_by_echoing_its_id() {
        let ids = decode_fitness_id_list(&LIST_REPLY).unwrap();

        assert_eq!(
            request_fitness_record_command(&ids[0]),
            vec![
                0x08, 0x71, 0x4A, 0x11, 0x0A, 0x0F, 0x0A, 0x0B, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18,
                0x1C, 0x20, 0x17, 0x28, 0x1E, 0x10, 0x01
            ]
        );
    }

    #[test]
    fn confirms_a_record_with_command_0x73() {
        let ids = decode_fitness_id_list(&LIST_REPLY).unwrap();

        assert_eq!(confirm_fitness_record_command(&ids[0])[..2], [0x08, 0x73]);
    }

    #[test]
    fn rejects_a_time_field_too_large_for_its_type() {
        let reply = [
            0x08, 0x70, 0x4A, 0x09, 0x12, 0x07, 0x0A, 0x05, 0x0A, 0x03, 0x10, 0xAC, 0x02,
        ];

        assert_eq!(
            decode_fitness_id_list(&reply),
            Err(Error::ValueOutOfRange {
                field: "month",
                value: 300
            })
        );
    }

    #[test]
    fn keeps_an_unlisted_record_kind() {
        assert_eq!(FitnessKind::from(6), FitnessKind::Other(6));
    }
}
