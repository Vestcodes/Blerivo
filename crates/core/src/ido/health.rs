use super::bytes::{byte_at, u16_at, u32_at};
use super::{Error, LongFrame, ShortFrame};

/// Bytes per BLE write of a long frame: the vendor app never raises the default MTU.
pub const LONG_FRAME_WRITE_LENGTH: usize = 20;

const HEALTH_DATA_COMMAND: u16 = 0x0004;
const HEALTH_SIZE_COMMAND: u16 = 0x0005;
const START_OPERATION: u8 = 0;
const STOP_OPERATION: u8 = 1;
const STOP_OFFSET: u16 = 0;
const TOTAL_SIZE_OFFSET: usize = 0;
const SIZE_ERROR_OFFSET: usize = 4;
const SIZE_OK: u8 = 0;
const OPERATION_OFFSET: usize = 0;
const DATA_TYPE_OFFSET: usize = 1;
const START_OFFSET_OFFSET: usize = 3;
const ITEM_COUNT_OFFSET: usize = 5;
const HAS_NEXT_OFFSET: usize = 13;
const HEADER_LENGTH: usize = 14;
const MORE_DAYS_PENDING: u8 = 1;
const TRANSFER_ABORT_COMMAND: u8 = 0x34;
const TRANSFER_ABORT_KEY: u8 = 0x02;
const ABORT_STATUS_OFFSET: usize = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HealthDataType {
    Spo2,
    Stress,
    HeartRate,
    Workout,
    Gps,
    Swim,
    Sleep,
    DailyActivity,
    Noise,
    Temperature,
    OneMinuteSport,
    BloodPressure,
    PlanSport,
    Respiration,
    BodyPower,
    Hrv,
    Other(u8),
}

impl From<u8> for HealthDataType {
    fn from(code: u8) -> Self {
        match code {
            1 => HealthDataType::Spo2,
            2 => HealthDataType::Stress,
            3 => HealthDataType::HeartRate,
            4 => HealthDataType::Workout,
            5 => HealthDataType::Gps,
            6 => HealthDataType::Swim,
            7 => HealthDataType::Sleep,
            8 => HealthDataType::DailyActivity,
            9 => HealthDataType::Noise,
            10 => HealthDataType::Temperature,
            11 => HealthDataType::OneMinuteSport,
            12 => HealthDataType::BloodPressure,
            13 => HealthDataType::PlanSport,
            14 => HealthDataType::Respiration,
            15 => HealthDataType::BodyPower,
            16 => HealthDataType::Hrv,
            other => HealthDataType::Other(other),
        }
    }
}

impl HealthDataType {
    pub fn code(self) -> u8 {
        match self {
            HealthDataType::Spo2 => 1,
            HealthDataType::Stress => 2,
            HealthDataType::HeartRate => 3,
            HealthDataType::Workout => 4,
            HealthDataType::Gps => 5,
            HealthDataType::Swim => 6,
            HealthDataType::Sleep => 7,
            HealthDataType::DailyActivity => 8,
            HealthDataType::Noise => 9,
            HealthDataType::Temperature => 10,
            HealthDataType::OneMinuteSport => 11,
            HealthDataType::BloodPressure => 12,
            HealthDataType::PlanSport => 13,
            HealthDataType::Respiration => 14,
            HealthDataType::BodyPower => 15,
            HealthDataType::Hrv => 16,
            HealthDataType::Other(code) => code,
        }
    }

    /// Day-type data resumes today's record from a saved item offset; workouts, GPS, swims, sleep and plans come
    /// by count.
    pub fn is_kept_by_day(self) -> bool {
        matches!(
            self,
            HealthDataType::Spo2
                | HealthDataType::Stress
                | HealthDataType::HeartRate
                | HealthDataType::DailyActivity
                | HealthDataType::Noise
                | HealthDataType::Temperature
                | HealthDataType::OneMinuteSport
                | HealthDataType::BloodPressure
                | HealthDataType::Respiration
                | HealthDataType::BodyPower
                | HealthDataType::Hrv
        )
    }
}

/// Today first; after a stop reply with more days pending, the next stored day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryDay {
    Earlier = 0,
    Today = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthQuery {
    pub data_type: HealthDataType,
    pub day: HistoryDay,
}

/// Payload bytes of one data record; `start_offset` is the day index of its first item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthRecord {
    pub data_type: HealthDataType,
    pub start_offset: u16,
    pub item_count: u16,
    pub bytes: Vec<u8>,
}

impl HealthRecord {
    /// The item today's next sync starts from; temperature and one-minute sport fetch their last item again.
    pub fn resume_offset(&self) -> u32 {
        let next_item = u32::from(self.start_offset) + u32::from(self.item_count);
        match self.data_type {
            HealthDataType::Temperature | HealthDataType::OneMinuteSport => {
                next_item.saturating_sub(1)
            }
            _ => next_item,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthReply {
    Record(HealthRecord),
    Stopped {
        data_type: HealthDataType,
        more_days_pending: bool,
    },
}

/// Opens a sync by asking how many bytes are pending.
pub fn health_size_request(sequence: u16) -> LongFrame {
    LongFrame {
        command: HEALTH_SIZE_COMMAND,
        sequence,
        payload: Vec::new(),
    }
}

/// The total pending bytes, a progress base.
pub fn decode_health_size(payload: &[u8]) -> Result<u32, Error> {
    let total_size = u32_at(payload, TOTAL_SIZE_OFFSET)?;
    match byte_at(payload, SIZE_ERROR_OFFSET)? {
        SIZE_OK => Ok(total_size),
        error_code => Err(Error::HealthSizeFailed { error_code }),
    }
}

/// `resume_offset` is the saved item offset for day-type data, otherwise 0.
pub fn health_sync_start_request(
    query: HealthQuery,
    resume_offset: u16,
    sequence: u16,
) -> LongFrame {
    health_data_request(START_OPERATION, query, resume_offset, sequence)
}

/// Closes a data type once its record arrived; the reply says whether more days are pending.
pub fn health_sync_stop_request(query: HealthQuery, sequence: u16) -> LongFrame {
    health_data_request(STOP_OPERATION, query, STOP_OFFSET, sequence)
}

fn health_data_request(operation: u8, query: HealthQuery, offset: u16, sequence: u16) -> LongFrame {
    let [offset_low, offset_high] = offset.to_le_bytes();
    LongFrame {
        command: HEALTH_DATA_COMMAND,
        sequence,
        payload: vec![
            operation,
            query.data_type.code(),
            query.day as u8,
            offset_low,
            offset_high,
        ],
    }
}

pub fn decode_health_reply(payload: &[u8]) -> Result<HealthReply, Error> {
    let record = payload.get(HEADER_LENGTH..).ok_or(Error::PayloadTooShort {
        length: payload.len(),
        needed: HEADER_LENGTH,
    })?;
    let data_type = HealthDataType::from(byte_at(payload, DATA_TYPE_OFFSET)?);
    match byte_at(payload, OPERATION_OFFSET)? {
        START_OPERATION => Ok(HealthReply::Record(HealthRecord {
            data_type,
            start_offset: u16_at(payload, START_OFFSET_OFFSET)?,
            item_count: u16_at(payload, ITEM_COUNT_OFFSET)?,
            bytes: record.to_vec(),
        })),
        STOP_OPERATION => Ok(HealthReply::Stopped {
            data_type,
            more_days_pending: byte_at(payload, HAS_NEXT_OFFSET)? == MORE_DAYS_PENDING,
        }),
        operation => Err(Error::UnknownHealthOperation { operation }),
    }
}

/// The status of a watch abort of the long-frame transfer, or `None` for any other short frame.
pub fn transfer_abort_status(frame: &ShortFrame) -> Option<u8> {
    let is_abort = frame.command == TRANSFER_ABORT_COMMAND && frame.key == TRANSFER_ABORT_KEY;
    frame
        .payload
        .get(ABORT_STATUS_OFFSET)
        .copied()
        .filter(|_| is_abort)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ido::decode_short_frame;

    const SLEEP_TODAY: HealthQuery = HealthQuery {
        data_type: HealthDataType::Sleep,
        day: HistoryDay::Today,
    };

    fn reply_header(operation: u8, has_next: u8) -> Vec<u8> {
        vec![
            operation, 0x07, 0x01, 0x05, 0x00, 0x02, 0x00, 0x28, 0x00, 0x04, 0x00, 0x00, 0x00,
            has_next,
        ]
    }

    #[test]
    fn writes_the_documented_sleep_sync_start() {
        assert_eq!(
            health_sync_start_request(SLEEP_TODAY, 0, 1).writes(LONG_FRAME_WRITE_LENGTH),
            Ok(vec![vec![
                0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x04, 0x00, 0x01, 0x00, 0x00, 0x07,
                0x01, 0x00, 0x00, 0xA0, 0x27
            ]])
        );
    }

    #[test]
    fn writes_the_health_size_request_with_an_empty_payload() {
        assert_eq!(
            health_size_request(2).writes(LONG_FRAME_WRITE_LENGTH),
            Ok(vec![vec![
                0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x0B, 0x00, 0x05, 0x00, 0x02, 0x00, 0x16, 0x36
            ]])
        );
    }

    #[test]
    fn resumes_an_earlier_day_from_its_offset() {
        let heart_rate_earlier = HealthQuery {
            data_type: HealthDataType::HeartRate,
            day: HistoryDay::Earlier,
        };

        assert_eq!(
            health_sync_start_request(heart_rate_earlier, 300, 4).payload,
            vec![0x00, 0x03, 0x00, 0x2C, 0x01]
        );
    }

    #[test]
    fn stops_with_operation_1_and_offset_0() {
        assert_eq!(
            health_sync_stop_request(SLEEP_TODAY, 3),
            LongFrame {
                command: 0x0004,
                sequence: 3,
                payload: vec![0x01, 0x07, 0x01, 0x00, 0x00],
            }
        );
    }

    #[test]
    fn reads_the_pending_health_size() {
        assert_eq!(
            decode_health_size(&[0x00, 0x10, 0x00, 0x00, 0x00]),
            Ok(4096)
        );
    }

    #[test]
    fn surfaces_a_health_size_error() {
        assert_eq!(
            decode_health_size(&[0x00, 0x10, 0x00, 0x00, 0x03]),
            Err(Error::HealthSizeFailed { error_code: 3 })
        );
    }

    #[test]
    fn splits_a_data_reply_into_header_fields_and_record_bytes() {
        let payload = [reply_header(0, 0), vec![0xAA, 0xBB]].concat();

        assert_eq!(
            decode_health_reply(&payload),
            Ok(HealthReply::Record(HealthRecord {
                data_type: HealthDataType::Sleep,
                start_offset: 5,
                item_count: 2,
                bytes: vec![0xAA, 0xBB],
            }))
        );
    }

    #[test]
    fn reads_more_days_pending_from_a_stop_reply() {
        assert_eq!(
            decode_health_reply(&reply_header(1, 1)),
            Ok(HealthReply::Stopped {
                data_type: HealthDataType::Sleep,
                more_days_pending: true,
            })
        );
    }

    #[test]
    fn rejects_an_undocumented_operation() {
        assert_eq!(
            decode_health_reply(&reply_header(2, 0)),
            Err(Error::UnknownHealthOperation { operation: 2 })
        );
    }

    #[test]
    fn rejects_a_header_cut_short() {
        assert_eq!(
            decode_health_reply(&reply_header(0, 0)[..13]),
            Err(Error::PayloadTooShort {
                length: 13,
                needed: 14
            })
        );
    }

    #[test]
    fn reads_the_status_of_a_transfer_abort_only() {
        let abort = decode_short_frame(&[0x34, 0x02, 0x05]);
        let other = decode_short_frame(&[0x34, 0x01, 0x05]);

        assert_eq!(
            (transfer_abort_status(&abort), transfer_abort_status(&other)),
            (Some(5), None)
        );
    }

    #[test]
    fn maps_every_documented_data_type() {
        let data_types: Vec<HealthDataType> = (1..=17).map(HealthDataType::from).collect();

        assert_eq!(
            data_types,
            vec![
                HealthDataType::Spo2,
                HealthDataType::Stress,
                HealthDataType::HeartRate,
                HealthDataType::Workout,
                HealthDataType::Gps,
                HealthDataType::Swim,
                HealthDataType::Sleep,
                HealthDataType::DailyActivity,
                HealthDataType::Noise,
                HealthDataType::Temperature,
                HealthDataType::OneMinuteSport,
                HealthDataType::BloodPressure,
                HealthDataType::PlanSport,
                HealthDataType::Respiration,
                HealthDataType::BodyPower,
                HealthDataType::Hrv,
                HealthDataType::Other(17),
            ]
        );
    }

    #[test]
    fn codes_every_data_type_back() {
        let codes: Vec<u8> = (1..=17)
            .map(|code| HealthDataType::from(code).code())
            .collect();

        assert_eq!(codes, (1..=17).collect::<Vec<u8>>());
    }

    #[test]
    fn keeps_by_day_every_type_but_workouts_gps_swims_sleep_and_plans() {
        let kept_by_day: Vec<u8> = (1..=17)
            .filter(|&code| HealthDataType::from(code).is_kept_by_day())
            .collect();

        assert_eq!(kept_by_day, vec![1, 2, 3, 8, 9, 10, 11, 12, 14, 15, 16]);
    }

    fn record(data_type: HealthDataType) -> HealthRecord {
        HealthRecord {
            data_type,
            start_offset: 40,
            item_count: 2,
            bytes: Vec::new(),
        }
    }

    #[test]
    fn resumes_past_the_last_item_received() {
        assert_eq!(record(HealthDataType::HeartRate).resume_offset(), 42);
    }

    #[test]
    fn resumes_temperature_at_its_last_item() {
        assert_eq!(record(HealthDataType::Temperature).resume_offset(), 41);
    }
}
