use super::Error;
use crate::protobuf::{
    decode_fields, encode_bytes_field, encode_varint_field, find_all_bytes, find_bytes,
};

pub(super) const ID_LENGTH: usize = 7;
const WEAR_PACKET_TYPE: u32 = 1;
const WEAR_PACKET_ID: u32 = 2;
const WEAR_PACKET_FITNESS: u32 = 10;
const FITNESS_ID_LIST: u32 = 2;
const FITNESS_ID_REQUEST_LIST: u32 = 2;
const FITNESS_ID_CONFIRM_LIST: u32 = 3;
const FITNESS_TYPE: u64 = 8;
const GET_TODAY_IDS: u64 = 1;
const GET_HISTORY_IDS: u64 = 2;
const REQUEST_IDS: u64 = 3;
const CONFIRM_IDS: u64 = 5;
const TIMESTAMP_END: usize = 4;
const VERSION_OFFSET: usize = 5;
const FLAGS_OFFSET: usize = 6;
const KIND_BIT: u8 = 0b1000_0000;
const DATA_TYPE_MASK: u8 = 0b0000_0011;
const SPORT_TYPE_LOW_SHIFT: u8 = 2;
const SPORT_TYPE_LOW_MASK: u8 = 0b0001_1111;
const SPORT_TYPE_MIDDLE_SHIFT: u8 = 4;
const SPORT_TYPE_MIDDLE_MASK: u8 = 0b0111;
const SPORT_TYPE_MIDDLE_POSITION: u16 = 5;
const SPORT_TYPE_TOP_BIT: u8 = 0b1000_0000;
const SPORT_TYPE_TOP_VALUE: u16 = 256;

/// What a stored sport record holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DataType {
    RecordPoints,
    Report,
    GpsTrack,
    Other(u8),
}

impl From<u8> for DataType {
    fn from(code: u8) -> Self {
        match code {
            0 => DataType::RecordPoints,
            1 => DataType::Report,
            2 => DataType::GpsTrack,
            other => DataType::Other(other),
        }
    }
}

/// `[start u32 LE][time zone, quarter hours][version][flags]`: names one stored record of a workout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FitnessId([u8; ID_LENGTH]);

impl FitnessId {
    pub(super) fn from_bytes(bytes: [u8; ID_LENGTH]) -> Self {
        FitnessId(bytes)
    }

    pub(super) fn bytes(&self) -> [u8; ID_LENGTH] {
        self.0
    }

    /// Records of one workout share the start time.
    pub(super) fn started_at(&self) -> u32 {
        let [first, second, third, fourth] = self.0[..TIMESTAMP_END] else {
            unreachable!("a fitness id is seven bytes");
        };
        u32::from_le_bytes([first, second, third, fourth])
    }

    pub(super) fn is_sport_data(&self) -> bool {
        self.0[FLAGS_OFFSET] & KIND_BIT != 0
    }

    pub(super) fn data_type(&self) -> DataType {
        DataType::from(self.0[FLAGS_OFFSET] & DATA_TYPE_MASK)
    }

    /// Bits 0-4 come from the flags, 5-7 from bits 4-6 of the version, whose bit 7 adds 256.
    pub(super) fn sport_type(&self) -> u16 {
        let version = self.0[VERSION_OFFSET];
        let low = u16::from((self.0[FLAGS_OFFSET] >> SPORT_TYPE_LOW_SHIFT) & SPORT_TYPE_LOW_MASK);
        let middle = u16::from((version >> SPORT_TYPE_MIDDLE_SHIFT) & SPORT_TYPE_MIDDLE_MASK);
        let top = if version & SPORT_TYPE_TOP_BIT == 0 {
            0
        } else {
            SPORT_TYPE_TOP_VALUE
        };
        top + (middle << SPORT_TYPE_MIDDLE_POSITION) + low
    }
}

pub(super) fn history_ids_command() -> Vec<u8> {
    fitness_command(GET_HISTORY_IDS, None)
}

pub(super) fn today_ids_command() -> Vec<u8> {
    fitness_command(GET_TODAY_IDS, None)
}

/// Asks for every record of one workout.
pub(super) fn request_records_command(ids: &[FitnessId]) -> Vec<u8> {
    fitness_command(REQUEST_IDS, Some((FITNESS_ID_REQUEST_LIST, ids)))
}

/// Lets the watch drop the records of one workout.
pub(super) fn confirm_records_command(ids: &[FitnessId]) -> Vec<u8> {
    fitness_command(CONFIRM_IDS, Some((FITNESS_ID_CONFIRM_LIST, ids)))
}

fn fitness_command(id: u64, ids: Option<(u32, &[FitnessId])>) -> Vec<u8> {
    let mut fitness = Vec::new();
    if let Some((field, ids)) = ids {
        let concatenated: Vec<u8> = ids.iter().flat_map(FitnessId::bytes).collect();
        encode_bytes_field(field, &concatenated, &mut fitness);
    }
    let mut packet = Vec::new();
    encode_varint_field(WEAR_PACKET_TYPE, FITNESS_TYPE, &mut packet);
    encode_varint_field(WEAR_PACKET_ID, id, &mut packet);
    encode_bytes_field(WEAR_PACKET_FITNESS, &fitness, &mut packet);
    packet
}

/// The ids a watch lists, none when the packet is empty; `None` for a packet that is something else.
pub(super) fn decode_ids_reply(packet: &[u8]) -> Result<Option<Vec<FitnessId>>, Error> {
    let Ok(fields) = decode_fields(packet) else {
        return Ok(None);
    };
    let Some(fitness) = find_bytes(&fields, WEAR_PACKET_FITNESS) else {
        return Ok(None);
    };
    let Ok(fitness_fields) = decode_fields(fitness) else {
        return Ok(None);
    };
    let only_ids = fitness_fields
        .iter()
        .all(|field| field.number == FITNESS_ID_LIST);
    if !only_ids {
        return Ok(None);
    }
    let concatenated: Vec<u8> = find_all_bytes(&fitness_fields, FITNESS_ID_LIST).concat();
    split_ids(&concatenated).map(Some)
}

fn split_ids(bytes: &[u8]) -> Result<Vec<FitnessId>, Error> {
    if !bytes.len().is_multiple_of(ID_LENGTH) {
        return Err(Error::FitnessIdsLength {
            length: bytes.len(),
        });
    }
    let (ids, _) = bytes.as_chunks::<ID_LENGTH>();
    Ok(ids.iter().copied().map(FitnessId::from_bytes).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT_ID: [u8; 7] = [0x00, 0x5E, 0xF9, 0x6A, 0x16, 0x00, 0x85];
    const POINTS_ID: [u8; 7] = [0x00, 0x5E, 0xF9, 0x6A, 0x16, 0x00, 0x84];

    #[test]
    fn asks_for_the_history_ids_with_the_documented_template() {
        assert_eq!(history_ids_command(), [0x08, 0x08, 0x10, 0x02, 0x52, 0x00]);
    }

    #[test]
    fn asks_for_todays_ids_with_the_documented_template() {
        assert_eq!(today_ids_command(), [0x08, 0x08, 0x10, 0x01, 0x52, 0x00]);
    }

    #[test]
    fn requests_the_records_of_a_workout_by_their_ids() {
        let ids = [REPORT_ID, POINTS_ID].map(FitnessId::from_bytes);
        let mut expected = vec![0x08, 0x08, 0x10, 0x03, 0x52, 0x10, 0x12, 0x0E];
        expected.extend(REPORT_ID);
        expected.extend(POINTS_ID);

        assert_eq!(request_records_command(&ids), expected);
    }

    #[test]
    fn confirms_the_records_of_a_workout_by_their_ids() {
        let ids = [REPORT_ID, POINTS_ID].map(FitnessId::from_bytes);
        let mut expected = vec![0x08, 0x08, 0x10, 0x05, 0x52, 0x10, 0x1A, 0x0E];
        expected.extend(REPORT_ID);
        expected.extend(POINTS_ID);

        assert_eq!(confirm_records_command(&ids), expected);
    }

    #[test]
    fn reads_the_start_time_as_little_endian_seconds() {
        assert_eq!(FitnessId::from_bytes(REPORT_ID).started_at(), 0x6AF9_5E00);
    }

    #[test]
    fn reads_the_kind_bit_of_the_flags() {
        assert_eq!(
            [REPORT_ID, [0, 0, 0, 0, 0, 0, 0x05]]
                .map(|bytes| FitnessId::from_bytes(bytes).is_sport_data()),
            [true, false]
        );
    }

    #[test]
    fn reads_the_data_type_from_the_low_flag_bits() {
        assert_eq!(
            [
                POINTS_ID,
                REPORT_ID,
                [0, 0, 0, 0, 0, 0, 0x82],
                [0, 0, 0, 0, 0, 0, 0x83]
            ]
            .map(|bytes| FitnessId::from_bytes(bytes).data_type()),
            [
                DataType::RecordPoints,
                DataType::Report,
                DataType::GpsTrack,
                DataType::Other(3)
            ]
        );
    }

    #[test]
    fn joins_the_sport_type_from_the_version_and_flag_bits() {
        let id = |version, flags| FitnessId::from_bytes([0, 0, 0, 0, 0, version, flags]);

        assert_eq!(
            [
                id(0x00, 0x85),
                id(0x10, 0x85),
                id(0x80, 0x85),
                id(0xF0, 0xFD)
            ]
            .map(|id| id.sport_type()),
            [1, 33, 257, 511]
        );
    }

    #[test]
    fn lists_the_ids_of_an_id_reply() {
        let mut fitness = Vec::new();
        encode_bytes_field(
            FITNESS_ID_LIST,
            &[REPORT_ID, POINTS_ID].concat(),
            &mut fitness,
        );
        let mut packet = Vec::new();
        encode_varint_field(WEAR_PACKET_TYPE, FITNESS_TYPE, &mut packet);
        encode_varint_field(WEAR_PACKET_ID, GET_HISTORY_IDS, &mut packet);
        encode_bytes_field(WEAR_PACKET_FITNESS, &fitness, &mut packet);

        assert_eq!(
            decode_ids_reply(&packet),
            Ok(Some(
                [REPORT_ID, POINTS_ID].map(FitnessId::from_bytes).to_vec()
            ))
        );
    }

    #[test]
    fn rejects_an_id_list_that_is_not_whole_ids() {
        let mut fitness = Vec::new();
        encode_bytes_field(FITNESS_ID_LIST, &[0; 8], &mut fitness);
        let mut packet = Vec::new();
        encode_bytes_field(WEAR_PACKET_FITNESS, &fitness, &mut packet);

        assert_eq!(
            decode_ids_reply(&packet),
            Err(Error::FitnessIdsLength { length: 8 })
        );
    }

    #[test]
    fn reads_a_packet_with_an_empty_payload_as_no_ids() {
        assert_eq!(
            decode_ids_reply(&history_ids_command()),
            Ok(Some(Vec::new()))
        );
    }

    #[test]
    fn ignores_a_fitness_packet_that_is_not_an_id_list() {
        let mut sport_status = Vec::new();
        encode_varint_field(24, 1, &mut sport_status);
        let mut packet = Vec::new();
        encode_bytes_field(WEAR_PACKET_FITNESS, &sport_status, &mut packet);

        assert_eq!(decode_ids_reply(&packet), Ok(None));
    }

    #[test]
    fn ignores_a_packet_without_a_fitness_payload() {
        let mut packet = Vec::new();
        encode_varint_field(WEAR_PACKET_TYPE, FITNESS_TYPE, &mut packet);

        assert_eq!(decode_ids_reply(&packet), Ok(None));
    }

    #[test]
    fn ignores_bytes_that_are_not_a_packet() {
        assert_eq!(decode_ids_reply(&[0x0A, 0x05, 0x01]), Ok(None));
    }
}
