use super::Error;
use super::frame::{DAILY_FILE, FileType, SPORT_FILE};
use super::sewear::{CommandId, command, reply_fields};
use super::sport::{SPORT_ID_LENGTH, SportId};
use crate::protobuf::{
    Field, decode_fields, encode_bytes_field, encode_varint_field, find_all_bytes,
    find_all_varints, find_bytes, find_varint,
};
use crate::time::LocalDateTime;
use crate::zh_common::{decode_time, nested, number};

const SETTING_MENU: u64 = 11;
const REQUEST_UPLOAD: CommandId = CommandId::new(SETTING_MENU, 136);
const UPLOAD_STATUS: CommandId = CommandId::new(SETTING_MENU, 137);
const GET_ID_LIST: CommandId = CommandId::new(SETTING_MENU, 138);
const DELETE_IDS: CommandId = CommandId::new(SETTING_MENU, 139);
const GET_TYPE_LIST: CommandId = CommandId::new(SETTING_MENU, 143);
const SETTING_MENU_FIELD: u32 = 14;
const APP_SEND_STATUS_FIELD: u32 = 56;
const DEVICE_SEND_STATUS_FIELD: u32 = 57;
const GET_ID_LIST_FIELD: u32 = 58;
const RETURN_ID_LIST_FIELD: u32 = 59;
const DELETE_IDS_FIELD: u32 = 60;
const RETURN_TYPE_LIST_FIELD: u32 = 65;
const FILE_TYPE_FIELD: u32 = 1;
const STATUS_FIELD: u32 = 2;
const FILE_SIZE_FIELD: u32 = 3;
const DAILY_DATA_TYPE_FIELD: u32 = 2;
const DAILY_TYPES_FIELD: u32 = 2;
const RECORD_TYPE_FIELD: u32 = 1;
const ID_COUNT_FIELD: u32 = 2;
const DATA_LENGTH_FIELD: u32 = 3;
const UPLOAD_FITNESS_LIST_FIELD: u32 = 4;
const UPLOAD_SPORT_IDS_FIELD: u32 = 5;
const FITNESS_LIST_FIELD: u32 = 1;
const SPORT_LIST_FIELD: u32 = 2;
const DELETE_FITNESS_LIST_FIELD: u32 = 2;
const DELETE_SPORT_LIST_FIELD: u32 = 3;
const LIST_ENTRY_FIELD: u32 = 1;
const TIME_FIELD: u32 = 1;
const KIND_FIELD: u32 = 2;
const LENGTH_FIELD: u32 = 3;
const STRUCT_VERSION_FIELD: u32 = 4;
const SPORT_IDS_FIELD: u32 = 1;
const SPORT_LENGTHS_FIELD: u32 = 2;
const SPORT_LENGTH_ENTRY_FIELD: u32 = 1;
const START: u64 = 1;
const SUCCESS: u64 = 1;
const FAIL: u64 = 2;
pub(super) const RECORD_KEY_LENGTH: usize = 9;

/// The fitness function type of a daily-file record; only the kinds named here are decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FitnessKind(pub u8);

impl FitnessKind {
    pub const DAILY: FitnessKind = FitnessKind(0);
    pub const SLEEP: FitnessKind = FitnessKind(1);
    pub const CONTINUOUS_HEART_RATE: FitnessKind = FitnessKind(2);
    pub const CONTINUOUS_SPO2: FitnessKind = FitnessKind(4);
    pub const SPOT_SPO2: FitnessKind = FitnessKind(5);
    pub const CONTINUOUS_STRESS: FitnessKind = FitnessKind(6);
    pub const EFFECTIVE_STANDING: FitnessKind = FitnessKind(11);
    pub const ACTIVITY_DURATION: FitnessKind = FitnessKind(12);
    pub const DRINK_WATER: FitnessKind = FitnessKind(24);
}

/// One record in the daily file; requests echo `encoded` back byte for byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FitnessRecordId {
    pub recorded_at: LocalDateTime,
    pub kind: FitnessKind,
    pub length: u32,
    pub struct_version: u8,
    encoded: Vec<u8>,
}

impl FitnessRecordId {
    /// The record's first nine bytes, by which the vendor finds it in the joined file.
    pub fn key(&self) -> [u8; RECORD_KEY_LENGTH] {
        let [year_low, year_high] = self.recorded_at.year.to_le_bytes();
        let time = self.recorded_at;
        [
            year_low,
            year_high,
            time.month,
            time.day,
            time.hour,
            time.minute,
            time.second,
            self.kind.0,
            self.struct_version,
        ]
    }
}

/// How many records of one kind Berry-Ring holds, and their bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordCount {
    pub kind: FitnessKind,
    pub records: u32,
    pub bytes: u32,
}

/// One workout in the sport file and its byte length there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SportRecordId {
    pub id: SportId,
    pub length: u32,
    encoded: [u8; SPORT_ID_LENGTH],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadOutcome {
    Success,
    Fail,
    Other(u64),
}

impl From<u64> for UploadOutcome {
    fn from(code: u64) -> Self {
        match code {
            SUCCESS => UploadOutcome::Success,
            FAIL => UploadOutcome::Fail,
            other => UploadOutcome::Other(other),
        }
    }
}

/// Sent by the watch once a file is through; success means the file can be parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadStatus {
    pub file_type: FileType,
    pub outcome: UploadOutcome,
    pub file_size: u32,
}

/// Starts a daily-data sync: the reply lists every stored record.
pub fn daily_id_list_command() -> Vec<u8> {
    id_list_command(DAILY_FILE)
}

/// Starts a workout sync: the reply lists every stored workout.
pub fn sport_id_list_command() -> Vec<u8> {
    id_list_command(SPORT_FILE)
}

/// Starts a Berry-Ring daily sync: the reply counts the records of each kind.
pub fn daily_type_list_command() -> Vec<u8> {
    setting_menu_command(GET_TYPE_LIST, GET_ID_LIST_FIELD, &get_id_list(DAILY_FILE))
}

/// Lists Berry-Ring's records of one kind; the reply is the daily id list, and kind 0 is written too.
pub fn daily_id_list_of_kind_command(kind: FitnessKind) -> Vec<u8> {
    let mut get_id_list = get_id_list(DAILY_FILE);
    encode_varint_field(DAILY_DATA_TYPE_FIELD, u64::from(kind.0), &mut get_id_list);
    setting_menu_command(GET_ID_LIST, GET_ID_LIST_FIELD, &get_id_list)
}

fn id_list_command(file_type: u8) -> Vec<u8> {
    setting_menu_command(GET_ID_LIST, GET_ID_LIST_FIELD, &get_id_list(file_type))
}

fn get_id_list(file_type: u8) -> Vec<u8> {
    let mut get_id_list = Vec::new();
    encode_varint_field(FILE_TYPE_FIELD, u64::from(file_type), &mut get_id_list);
    get_id_list
}

/// A ring with nothing stored may omit the counts, which reads as no kinds.
pub fn decode_daily_type_list(sewear: &[u8]) -> Result<Vec<RecordCount>, Error> {
    let fields = reply_fields(sewear, GET_TYPE_LIST)?;
    let setting_menu = nested(&fields, SETTING_MENU_FIELD, "setting_menu")?;
    let type_list = nested(
        &setting_menu,
        RETURN_TYPE_LIST_FIELD,
        "device_response_type_list",
    )?;
    let Some(list) = find_bytes(&type_list, DAILY_TYPES_FIELD) else {
        return Ok(Vec::new());
    };
    find_all_bytes(&decode_fields(list)?, LIST_ENTRY_FIELD)
        .into_iter()
        .map(record_count)
        .collect()
}

fn record_count(encoded: &[u8]) -> Result<RecordCount, Error> {
    let fields = decode_fields(encoded)?;
    Ok(RecordCount {
        kind: FitnessKind(number(&fields, RECORD_TYPE_FIELD, "daily_data_type")?),
        records: number(&fields, ID_COUNT_FIELD, "id_count")?,
        bytes: number(&fields, DATA_LENGTH_FIELD, "data_len")?,
    })
}

/// A watch with nothing stored may omit the list, which reads as no records.
pub fn decode_fitness_id_list(sewear: &[u8]) -> Result<Vec<FitnessRecordId>, Error> {
    let fields = reply_fields(sewear, GET_ID_LIST)?;
    let id_list = returned_id_list(&fields)?;
    let Some(list) = find_bytes(&id_list, FITNESS_LIST_FIELD) else {
        return Ok(Vec::new());
    };
    find_all_bytes(&decode_fields(list)?, LIST_ENTRY_FIELD)
        .into_iter()
        .map(fitness_record_id)
        .collect()
}

fn fitness_record_id(encoded: &[u8]) -> Result<FitnessRecordId, Error> {
    let fields = decode_fields(encoded)?;
    Ok(FitnessRecordId {
        recorded_at: decode_time(&nested(&fields, TIME_FIELD, "time")?)?,
        kind: FitnessKind(number(&fields, KIND_FIELD, "fitness_function_type")?),
        length: number(&fields, LENGTH_FIELD, "fitness_data_len")?,
        struct_version: number(&fields, STRUCT_VERSION_FIELD, "data_struct_ver")?,
        encoded: encoded.to_vec(),
    })
}

/// Pairs each 7-byte id with its length; a watch with no workouts may omit the list.
pub fn decode_sport_id_list(sewear: &[u8]) -> Result<Vec<SportRecordId>, Error> {
    let fields = reply_fields(sewear, GET_ID_LIST)?;
    let id_list = returned_id_list(&fields)?;
    let Some(list) = find_bytes(&id_list, SPORT_LIST_FIELD) else {
        return Ok(Vec::new());
    };
    let list = decode_fields(list)?;
    let joined_ids = find_bytes(&list, SPORT_IDS_FIELD).unwrap_or_default();
    let (ids, remainder) = joined_ids.as_chunks::<SPORT_ID_LENGTH>();
    if !remainder.is_empty() {
        return Err(Error::UnalignedSportIds {
            length: joined_ids.len(),
        });
    }
    let lengths = match find_bytes(&list, SPORT_LENGTHS_FIELD) {
        Some(bytes) => find_all_varints(&decode_fields(bytes)?, SPORT_LENGTH_ENTRY_FIELD)?,
        None => Vec::new(),
    };
    if lengths.len() != ids.len() {
        return Err(Error::SportIdCountMismatch {
            ids: ids.len(),
            lengths: lengths.len(),
        });
    }
    ids.iter()
        .zip(lengths)
        .map(|(id, length)| sport_record_id(*id, length))
        .collect()
}

fn sport_record_id(encoded: [u8; SPORT_ID_LENGTH], length: u64) -> Result<SportRecordId, Error> {
    Ok(SportRecordId {
        id: SportId::from_bytes(encoded),
        length: u32::try_from(length).map_err(|_| Error::ValueOutOfRange {
            field: "len_list",
            value: length,
        })?,
        encoded,
    })
}

fn returned_id_list<'a>(fields: &[Field<'a>]) -> Result<Vec<Field<'a>>, Error> {
    let setting_menu = nested(fields, SETTING_MENU_FIELD, "setting_menu")?;
    Ok(nested(
        &setting_menu,
        RETURN_ID_LIST_FIELD,
        "bigfile_fitness_return_id_list",
    )?)
}

/// Asks for the listed records as one file of their summed length.
pub fn request_daily_upload_command(ids: &[FitnessRecordId]) -> Vec<u8> {
    let file_size = ids.iter().map(|id| u64::from(id.length)).sum();
    let mut send_status = upload_header(DAILY_FILE, file_size);
    encode_bytes_field(
        UPLOAD_FITNESS_LIST_FIELD,
        &fitness_list(ids),
        &mut send_status,
    );
    setting_menu_command(REQUEST_UPLOAD, APP_SEND_STATUS_FIELD, &send_status)
}

/// Asks for the listed workouts as one file of their summed length.
pub fn request_sport_upload_command(ids: &[SportRecordId]) -> Vec<u8> {
    let file_size = ids.iter().map(|id| u64::from(id.length)).sum();
    let mut send_status = upload_header(SPORT_FILE, file_size);
    encode_bytes_field(UPLOAD_SPORT_IDS_FIELD, &sport_ids(ids), &mut send_status);
    setting_menu_command(REQUEST_UPLOAD, APP_SEND_STATUS_FIELD, &send_status)
}

fn upload_header(file_type: u8, file_size: u64) -> Vec<u8> {
    let mut send_status = Vec::new();
    encode_varint_field(FILE_TYPE_FIELD, u64::from(file_type), &mut send_status);
    encode_varint_field(STATUS_FIELD, START, &mut send_status);
    encode_varint_field(FILE_SIZE_FIELD, file_size, &mut send_status);
    send_status
}

pub fn decode_upload_status(sewear: &[u8]) -> Result<UploadStatus, Error> {
    let fields = reply_fields(sewear, UPLOAD_STATUS)?;
    let setting_menu = nested(&fields, SETTING_MENU_FIELD, "setting_menu")?;
    let status = nested(
        &setting_menu,
        DEVICE_SEND_STATUS_FIELD,
        "logfile_device_control_send_status",
    )?;
    Ok(UploadStatus {
        file_type: FileType::from(number::<u8>(&status, FILE_TYPE_FIELD, "type")?),
        outcome: UploadOutcome::from(find_varint(&status, STATUS_FIELD).unwrap_or(0)),
        file_size: number(&status, FILE_SIZE_FIELD, "file_size")?,
    })
}

/// Sent once every record of the file is parsed, so the watch can release them.
pub fn delete_daily_records_command(ids: &[FitnessRecordId]) -> Vec<u8> {
    let mut delete_ids = Vec::new();
    encode_varint_field(FILE_TYPE_FIELD, u64::from(DAILY_FILE), &mut delete_ids);
    encode_bytes_field(
        DELETE_FITNESS_LIST_FIELD,
        &fitness_list(ids),
        &mut delete_ids,
    );
    setting_menu_command(DELETE_IDS, DELETE_IDS_FIELD, &delete_ids)
}

/// Sent once every workout is parsed; the facts list only the ids, not their lengths.
pub fn delete_sport_records_command(ids: &[SportRecordId]) -> Vec<u8> {
    let mut sport_list = Vec::new();
    encode_bytes_field(SPORT_IDS_FIELD, &sport_ids(ids), &mut sport_list);
    let mut delete_ids = Vec::new();
    encode_varint_field(FILE_TYPE_FIELD, u64::from(SPORT_FILE), &mut delete_ids);
    encode_bytes_field(DELETE_SPORT_LIST_FIELD, &sport_list, &mut delete_ids);
    setting_menu_command(DELETE_IDS, DELETE_IDS_FIELD, &delete_ids)
}

fn fitness_list(ids: &[FitnessRecordId]) -> Vec<u8> {
    let mut list = Vec::new();
    for id in ids {
        encode_bytes_field(LIST_ENTRY_FIELD, &id.encoded, &mut list);
    }
    list
}

fn sport_ids(ids: &[SportRecordId]) -> Vec<u8> {
    ids.iter().flat_map(|id| id.encoded).collect()
}

fn setting_menu_command(id: CommandId, field: u32, message: &[u8]) -> Vec<u8> {
    let mut setting_menu = Vec::new();
    encode_bytes_field(field, message, &mut setting_menu);
    let mut sewear = command(id);
    encode_bytes_field(SETTING_MENU_FIELD, &setting_menu, &mut sewear);
    sewear
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{UnixSeconds, UtcOffset};
    use crate::zh_berry::SportDataType;

    const FITNESS_LIST_REPLY: [u8; 66] = [
        0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72, 0x3B, 0xDA, 0x03, 0x38, 0x0A, 0x36, 0x0A, 0x19, 0x0A,
        0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1C, 0x20, 0x17, 0x28, 0x1E, 0x30, 0x00, 0x10,
        0x01, 0x18, 0xF5, 0x06, 0x20, 0x01, 0x28, 0xB4, 0x24, 0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA,
        0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10, 0x00, 0x18, 0x9C,
        0x02, 0x20, 0x01, 0x28, 0x99, 0x01,
    ];

    const SPORT_LIST_REPLY: [u8; 34] = [
        0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72, 0x1B, 0xDA, 0x03, 0x18, 0x12, 0x16, 0x0A, 0x0E, 0x28,
        0x8E, 0x0B, 0x6B, 0x16, 0xB2, 0x55, 0x38, 0x9C, 0x0B, 0x6B, 0xEC, 0x01, 0x14, 0x12, 0x04,
        0x08, 0x28, 0x08, 0x09,
    ];

    fn sport_list_reply(joined_ids: &[u8]) -> Vec<u8> {
        let mut sport_list = Vec::new();
        encode_bytes_field(SPORT_IDS_FIELD, joined_ids, &mut sport_list);
        let mut id_list = Vec::new();
        encode_bytes_field(SPORT_LIST_FIELD, &sport_list, &mut id_list);
        setting_menu_command(GET_ID_LIST, RETURN_ID_LIST_FIELD, &id_list)
    }

    #[test]
    fn encodes_the_documented_daily_and_sport_id_list_requests() {
        assert_eq!(
            (daily_id_list_command(), sport_id_list_command()),
            (
                vec![
                    0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72, 0x05, 0xD2, 0x03, 0x02, 0x08, 0x0F
                ],
                vec![
                    0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72, 0x05, 0xD2, 0x03, 0x02, 0x08, 0x07
                ]
            )
        );
    }

    #[test]
    fn encodes_the_documented_ring_type_list_request() {
        assert_eq!(
            daily_type_list_command(),
            vec![
                0x08, 0x0B, 0x10, 0x8F, 0x01, 0x72, 0x05, 0xD2, 0x03, 0x02, 0x08, 0x0F
            ]
        );
    }

    #[test]
    fn lists_the_records_of_one_kind_even_kind_0() {
        assert_eq!(
            daily_id_list_of_kind_command(FitnessKind::DAILY),
            vec![
                0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72, 0x07, 0xD2, 0x03, 0x04, 0x08, 0x0F, 0x10, 0x00
            ]
        );
    }

    #[test]
    fn decodes_the_record_count_and_bytes_of_each_kind() {
        let reply = [
            0x08, 0x0B, 0x10, 0x8F, 0x01, 0x72, 0x21, 0x8A, 0x04, 0x1E, 0x08, 0x0F, 0x12, 0x1A,
            0x0A, 0x07, 0x08, 0x02, 0x10, 0x01, 0x18, 0xDE, 0x02, 0x0A, 0x06, 0x08, 0x0B, 0x10,
            0x00, 0x18, 0x00, 0x0A, 0x07, 0x08, 0x06, 0x10, 0x02, 0x18, 0xB8, 0x02,
        ];
        let count = |kind, records, bytes| RecordCount {
            kind,
            records,
            bytes,
        };

        assert_eq!(
            decode_daily_type_list(&reply),
            Ok(vec![
                count(FitnessKind::CONTINUOUS_HEART_RATE, 1, 350),
                count(FitnessKind::EFFECTIVE_STANDING, 0, 0),
                count(FitnessKind::CONTINUOUS_STRESS, 2, 312),
            ])
        );
    }

    #[test]
    fn reads_a_type_list_without_counts_as_no_kinds() {
        let reply = setting_menu_command(GET_TYPE_LIST, RETURN_TYPE_LIST_FIELD, &[0x08, 0x0F]);

        assert_eq!(decode_daily_type_list(&reply), Ok(vec![]));
    }

    #[test]
    fn decodes_each_record_time_kind_length_and_version() {
        let ids = decode_fitness_id_list(&FITNESS_LIST_REPLY).unwrap();
        let summary: Vec<_> = ids
            .iter()
            .map(|id| (id.recorded_at, id.kind, id.length, id.struct_version))
            .collect();

        assert_eq!(
            summary,
            vec![
                (
                    LocalDateTime {
                        year: 2026,
                        month: 11,
                        day: 28,
                        hour: 23,
                        minute: 30,
                        second: 0
                    },
                    FitnessKind::SLEEP,
                    885,
                    1
                ),
                (
                    LocalDateTime {
                        year: 2026,
                        month: 11,
                        day: 29,
                        hour: 0,
                        minute: 0,
                        second: 0
                    },
                    FitnessKind::DAILY,
                    284,
                    1
                ),
            ]
        );
    }

    #[test]
    fn builds_the_nine_byte_record_key() {
        let ids = decode_fitness_id_list(&FITNESS_LIST_REPLY).unwrap();

        assert_eq!(
            ids[0].key(),
            [0xEA, 0x07, 0x0B, 0x1C, 0x17, 0x1E, 0x00, 0x01, 0x01]
        );
    }

    #[test]
    fn reads_a_reply_without_a_list_as_no_records() {
        let reply = setting_menu_command(GET_ID_LIST, RETURN_ID_LIST_FIELD, &[]);

        assert_eq!(decode_fitness_id_list(&reply), Ok(vec![]));
    }

    #[test]
    fn rejects_an_id_list_reply_without_the_setting_menu() {
        assert_eq!(
            decode_fitness_id_list(&command(GET_ID_LIST)),
            Err(Error::MissingField {
                field: "setting_menu"
            })
        );
    }

    #[test]
    fn requests_the_daily_file_with_the_echoed_ids_and_summed_length() {
        let ids = decode_fitness_id_list(&FITNESS_LIST_REPLY).unwrap();

        assert_eq!(
            request_daily_upload_command(&ids),
            vec![
                0x08, 0x0B, 0x10, 0x88, 0x01, 0x72, 0x42, 0xC2, 0x03, 0x3F, 0x08, 0x0F, 0x10, 0x01,
                0x18, 0x91, 0x09, 0x22, 0x36, 0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
                0x18, 0x1C, 0x20, 0x17, 0x28, 0x1E, 0x30, 0x00, 0x10, 0x01, 0x18, 0xF5, 0x06, 0x20,
                0x01, 0x28, 0xB4, 0x24, 0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18,
                0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10, 0x00, 0x18, 0x9C, 0x02, 0x20, 0x01,
                0x28, 0x99, 0x01
            ]
        );
    }

    #[test]
    fn deletes_the_daily_records_by_their_echoed_ids() {
        let ids = decode_fitness_id_list(&FITNESS_LIST_REPLY).unwrap();

        assert_eq!(
            delete_daily_records_command(&ids),
            vec![
                0x08, 0x0B, 0x10, 0x8B, 0x01, 0x72, 0x3D, 0xE2, 0x03, 0x3A, 0x08, 0x0F, 0x12, 0x36,
                0x0A, 0x19, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1C, 0x20, 0x17, 0x28,
                0x1E, 0x30, 0x00, 0x10, 0x01, 0x18, 0xF5, 0x06, 0x20, 0x01, 0x28, 0xB4, 0x24, 0x0A,
                0x19, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00,
                0x30, 0x00, 0x10, 0x00, 0x18, 0x9C, 0x02, 0x20, 0x01, 0x28, 0x99, 0x01
            ]
        );
    }

    #[test]
    fn decodes_each_sport_id_with_its_length() {
        assert_eq!(
            decode_sport_id_list(&SPORT_LIST_REPLY).map(|ids| ids[0].id),
            Ok(SportId {
                started_at: UnixSeconds(1_795_919_400),
                utc_offset: UtcOffset { minutes: 330 },
                sport_type: 373,
                version: 2,
                data_type: SportDataType::Summary,
            })
        );
    }

    #[test]
    fn pairs_sport_ids_with_their_lengths_in_order() {
        let lengths = decode_sport_id_list(&SPORT_LIST_REPLY)
            .map(|ids| ids.iter().map(|id| id.length).collect::<Vec<_>>());

        assert_eq!(lengths, Ok(vec![40, 9]));
    }

    #[test]
    fn rejects_sport_ids_that_split_an_id() {
        assert_eq!(
            decode_sport_id_list(&sport_list_reply(&[0; 8])),
            Err(Error::UnalignedSportIds { length: 8 })
        );
    }

    #[test]
    fn rejects_sport_ids_without_a_length_each() {
        assert_eq!(
            decode_sport_id_list(&sport_list_reply(&[0; 7])),
            Err(Error::SportIdCountMismatch { ids: 1, lengths: 0 })
        );
    }

    #[test]
    fn requests_the_sport_file_with_the_ids_and_summed_length() {
        let ids = decode_sport_id_list(&SPORT_LIST_REPLY).unwrap();

        assert_eq!(
            request_sport_upload_command(&ids),
            vec![
                0x08, 0x0B, 0x10, 0x88, 0x01, 0x72, 0x19, 0xC2, 0x03, 0x16, 0x08, 0x07, 0x10, 0x01,
                0x18, 0x31, 0x2A, 0x0E, 0x28, 0x8E, 0x0B, 0x6B, 0x16, 0xB2, 0x55, 0x38, 0x9C, 0x0B,
                0x6B, 0xEC, 0x01, 0x14
            ]
        );
    }

    #[test]
    fn deletes_the_workouts_by_their_ids() {
        let ids = decode_sport_id_list(&SPORT_LIST_REPLY).unwrap();

        assert_eq!(
            delete_sport_records_command(&ids),
            vec![
                0x08, 0x0B, 0x10, 0x8B, 0x01, 0x72, 0x17, 0xE2, 0x03, 0x14, 0x08, 0x07, 0x1A, 0x10,
                0x0A, 0x0E, 0x28, 0x8E, 0x0B, 0x6B, 0x16, 0xB2, 0x55, 0x38, 0x9C, 0x0B, 0x6B, 0xEC,
                0x01, 0x14
            ]
        );
    }

    #[test]
    fn decodes_a_successful_daily_upload_status() {
        let reply = [
            0x08, 0x0B, 0x10, 0x89, 0x01, 0x72, 0x0A, 0xCA, 0x03, 0x07, 0x08, 0x0F, 0x10, 0x01,
            0x18, 0x91, 0x09,
        ];

        assert_eq!(
            decode_upload_status(&reply),
            Ok(UploadStatus {
                file_type: FileType::Daily,
                outcome: UploadOutcome::Success,
                file_size: 1_169,
            })
        );
    }

    #[test]
    fn maps_the_upload_outcomes() {
        let outcomes: Vec<_> = [1, 2, 3].into_iter().map(UploadOutcome::from).collect();

        assert_eq!(
            outcomes,
            vec![
                UploadOutcome::Success,
                UploadOutcome::Fail,
                UploadOutcome::Other(3)
            ]
        );
    }
}
