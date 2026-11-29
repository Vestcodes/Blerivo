use super::clock::WatchSeconds;
use super::fields::{require_length, u16_le, u32_le, whole_records};
use super::heart_rate::VALID_BPM;
use super::{Error, encode_frame};

const MOVEMENT_SUMMARY_COMMAND: u8 = 0x37;
const TRAINING_COMMAND: u8 = 0xB2;
const TRAINING_REALTIME_COMMAND: u8 = 0x57;
const LIST_REQUEST: u8 = 0x00;
const LIST_REPLY: u8 = 0x01;
const DETAIL_REQUEST: u8 = 0x02;
const DETAIL_REPLY: u8 = 0x03;
const HEART_RATE_REQUEST: u8 = 0x04;
const HEART_RATE_REPLY: u8 = 0x05;
const SUMMARY_LENGTH: usize = 24;
const SUMMARY_COUNT: usize = 3;
const LIST_ENTRY_LENGTH: usize = 5;
const DETAIL_HEADER_LENGTH: usize = 2;
const HEART_RATE_HEADER_LENGTH: usize = 4;
const REALTIME_LENGTH: usize = 18;
const SUMMARY_START: usize = 0;
const SUMMARY_END: usize = 4;
const SUMMARY_ACTIVE_TIME: usize = 8;
const SUMMARY_SPORT_TYPE: usize = 11;
const SUMMARY_STEPS: usize = 12;
const SUMMARY_DISTANCE: usize = 16;
const SUMMARY_CALORIES: usize = 20;
const REPLY_ID: usize = 1;
const NEXT_OFFSET: usize = 2;
const PROGRESS_STATE: usize = 0;
const PROGRESS_BPM: usize = 1;
const PROGRESS_STEPS: usize = 2;
const PROGRESS_TRAINING_TIME: usize = 6;
const PROGRESS_DISTANCE: usize = 10;
const PROGRESS_CALORIES: usize = 12;
const PROGRESS_START: usize = 14;
const EMPTY_SLOT: WatchSeconds = WatchSeconds(0);
const LAST_HEART_RATE_PART: u16 = 0xFFFF;

/// A workout's totals; the facts state no unit for active time, distance or calories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutSummary {
    pub started_at: WatchSeconds,
    pub ended_at: WatchSeconds,
    pub active_time: u16,
    pub sport_type: u8,
    pub steps: u32,
    pub distance: u32,
    pub calories: u16,
}

/// A stored workout; its id is its position in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutEntry {
    pub id: u8,
    pub started_at: WatchSeconds,
    pub sport_type: u8,
}

/// Part of a workout's heart rates; the vendor app spaces them by 10 of an unstated unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkoutHeartRatePart {
    pub id: u8,
    pub next_offset: Option<u16>,
    pub bpm: Vec<Option<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkoutReply {
    List(Vec<WorkoutEntry>),
    Detail { id: u8, summary: WorkoutSummary },
    HeartRate(WorkoutHeartRatePart),
}

/// The running workout; the facts state no unit for training time, distance or calories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutProgress {
    pub state: u8,
    pub bpm: u8,
    pub steps: u32,
    pub training_time: u32,
    pub distance: u16,
    pub calories: u16,
    pub started_at: WatchSeconds,
}

/// The last three workouts, answered on 0x37 with exactly three summaries.
pub fn movement_summary_request() -> Vec<u8> {
    encode_frame(MOVEMENT_SUMMARY_COMMAND, &[]).expect("an empty payload always fits a frame")
}

pub fn decode_movement_summary(payload: &[u8]) -> Result<[WorkoutSummary; SUMMARY_COUNT], Error> {
    if payload.len() != SUMMARY_LENGTH * SUMMARY_COUNT {
        return Err(Error::UnexpectedPayloadLength {
            length: payload.len(),
            expected: SUMMARY_LENGTH * SUMMARY_COUNT,
        });
    }
    Ok(std::array::from_fn(|index| {
        workout_summary(&payload[index * SUMMARY_LENGTH..])
    }))
}

/// Bytes 10, 22 and 23 of the 24-byte layout are not read.
fn workout_summary(bytes: &[u8]) -> WorkoutSummary {
    WorkoutSummary {
        started_at: WatchSeconds(u32_le(bytes, SUMMARY_START)),
        ended_at: WatchSeconds(u32_le(bytes, SUMMARY_END)),
        active_time: u16_le(bytes, SUMMARY_ACTIVE_TIME),
        sport_type: bytes[SUMMARY_SPORT_TYPE],
        steps: u32_le(bytes, SUMMARY_STEPS),
        distance: u32_le(bytes, SUMMARY_DISTANCE),
        calories: u16_le(bytes, SUMMARY_CALORIES),
    }
}

pub fn workout_list_request() -> Vec<u8> {
    training_command(&[LIST_REQUEST])
}

pub fn workout_detail_request(id: u8) -> Vec<u8> {
    training_command(&[DETAIL_REQUEST, id])
}

/// Start with offset 0, then ask again from each reply's `next_offset` until it is `None`.
pub fn workout_heart_rate_request(id: u8, offset: u16) -> Vec<u8> {
    let [high, low] = offset.to_be_bytes();
    training_command(&[HEART_RATE_REQUEST, id, high, low])
}

fn training_command(payload: &[u8]) -> Vec<u8> {
    encode_frame(TRAINING_COMMAND, payload).expect("a short payload always fits a frame")
}

pub fn decode_workout_reply(payload: &[u8]) -> Result<WorkoutReply, Error> {
    let (&subcommand, body) = payload.split_first().ok_or(Error::EmptyPayload)?;
    match subcommand {
        LIST_REPLY => Ok(WorkoutReply::List(workout_entries(body)?)),
        DETAIL_REPLY => workout_detail(payload),
        HEART_RATE_REPLY => Ok(WorkoutReply::HeartRate(workout_heart_rates(payload)?)),
        subcommand => Err(Error::UnexpectedSubcommand { subcommand }),
    }
}

/// Five bytes per slot: the start time, then the sport type; a slot with time 0 is empty.
fn workout_entries(body: &[u8]) -> Result<Vec<WorkoutEntry>, Error> {
    Ok(whole_records::<LIST_ENTRY_LENGTH>(body)?
        .iter()
        .zip(0..=u8::MAX)
        .map(|([time @ .., sport_type], id)| WorkoutEntry {
            id,
            started_at: WatchSeconds(u32::from_le_bytes(*time)),
            sport_type: *sport_type,
        })
        .filter(|entry| entry.started_at != EMPTY_SLOT)
        .collect())
}

fn workout_detail(payload: &[u8]) -> Result<WorkoutReply, Error> {
    require_length(payload, DETAIL_HEADER_LENGTH + SUMMARY_LENGTH)?;
    Ok(WorkoutReply::Detail {
        id: payload[REPLY_ID],
        summary: workout_summary(&payload[DETAIL_HEADER_LENGTH..]),
    })
}

fn workout_heart_rates(payload: &[u8]) -> Result<WorkoutHeartRatePart, Error> {
    require_length(payload, HEART_RATE_HEADER_LENGTH)?;
    let next_offset = u16::from_be_bytes([payload[NEXT_OFFSET], payload[NEXT_OFFSET + 1]]);
    Ok(WorkoutHeartRatePart {
        id: payload[REPLY_ID],
        next_offset: (next_offset != LAST_HEART_RATE_PART).then_some(next_offset),
        bpm: payload[HEART_RATE_HEADER_LENGTH..]
            .iter()
            .map(|bpm| VALID_BPM.contains(bpm).then_some(*bpm))
            .collect(),
    })
}

pub fn workout_progress_request() -> Vec<u8> {
    encode_frame(TRAINING_REALTIME_COMMAND, &[]).expect("an empty payload always fits a frame")
}

pub fn decode_workout_progress(payload: &[u8]) -> Result<WorkoutProgress, Error> {
    require_length(payload, REALTIME_LENGTH)?;
    Ok(WorkoutProgress {
        state: payload[PROGRESS_STATE],
        bpm: payload[PROGRESS_BPM],
        steps: u32_le(payload, PROGRESS_STEPS),
        training_time: u32_le(payload, PROGRESS_TRAINING_TIME),
        distance: u16_le(payload, PROGRESS_DISTANCE),
        calories: u16_le(payload, PROGRESS_CALORIES),
        started_at: WatchSeconds(u32_le(payload, PROGRESS_START)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EIGHT_AM_IN_INDIA: WatchSeconds = WatchSeconds(1_795_910_400);
    const RUN: [u8; SUMMARY_LENGTH] = [
        0x00, 0x6B, 0x0B, 0x6B, 0x08, 0x72, 0x0B, 0x6B, 0xDC, 0x05, 0x00, 0x01, 0x80, 0x0D, 0x00,
        0x00, 0xC4, 0x09, 0x00, 0x00, 0xB4, 0x00, 0x00, 0x00,
    ];
    const RUN_SUMMARY: WorkoutSummary = WorkoutSummary {
        started_at: EIGHT_AM_IN_INDIA,
        ended_at: WatchSeconds(1_795_912_200),
        active_time: 1_500,
        sport_type: 1,
        steps: 3_456,
        distance: 2_500,
        calories: 180,
    };

    #[test]
    fn builds_the_documented_movement_summary_query() {
        assert_eq!(
            movement_summary_request(),
            vec![0xFE, 0xEA, 0x10, 0x05, 0x37]
        );
    }

    #[test]
    fn reads_the_third_of_three_24_byte_summaries() {
        let mut payload = vec![0; 2 * SUMMARY_LENGTH];
        payload.extend_from_slice(&RUN);

        assert_eq!(
            decode_movement_summary(&payload).map(|summaries| summaries[2]),
            Ok(RUN_SUMMARY)
        );
    }

    #[test]
    fn rejects_a_movement_summary_of_any_other_length() {
        assert_eq!(
            decode_movement_summary(&RUN),
            Err(Error::UnexpectedPayloadLength {
                length: 24,
                expected: 72
            })
        );
    }

    #[test]
    fn builds_the_documented_workout_list_query() {
        assert_eq!(
            workout_list_request(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0xB2, 0x00]
        );
    }

    #[test]
    fn asks_a_workout_detail_by_id() {
        assert_eq!(
            workout_detail_request(4),
            vec![0xFE, 0xEA, 0x10, 0x07, 0xB2, 0x02, 0x04]
        );
    }

    #[test]
    fn asks_workout_heart_rates_from_a_big_endian_offset() {
        assert_eq!(
            workout_heart_rate_request(3, 0x0102),
            vec![0xFE, 0xEA, 0x10, 0x09, 0xB2, 0x04, 0x03, 0x01, 0x02]
        );
    }

    #[test]
    fn numbers_listed_workouts_by_position_and_skips_empty_slots() {
        let payload = [
            0x01, 0x00, 0x6B, 0x0B, 0x6B, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x79, 0x0B,
            0x6B, 0x07,
        ];

        assert_eq!(
            decode_workout_reply(&payload),
            Ok(WorkoutReply::List(vec![
                WorkoutEntry {
                    id: 0,
                    started_at: EIGHT_AM_IN_INDIA,
                    sport_type: 1
                },
                WorkoutEntry {
                    id: 2,
                    started_at: WatchSeconds(1_795_914_000),
                    sport_type: 7
                },
            ]))
        );
    }

    #[test]
    fn rejects_a_list_that_splits_an_entry() {
        assert_eq!(
            decode_workout_reply(&[0x01, 0x00, 0x6B]),
            Err(Error::InvalidRecordLength {
                length: 2,
                record_length: 5
            })
        );
    }

    #[test]
    fn reads_a_workout_detail_after_its_id() {
        let mut payload = vec![0x03, 0x04];
        payload.extend_from_slice(&RUN);

        assert_eq!(
            decode_workout_reply(&payload),
            Ok(WorkoutReply::Detail {
                id: 4,
                summary: RUN_SUMMARY
            })
        );
    }

    #[test]
    fn rejects_a_detail_shorter_than_26_bytes() {
        assert_eq!(
            decode_workout_reply(&[0x03, 0x04, 0x00]),
            Err(Error::PayloadTooShort {
                length: 3,
                minimum: 26
            })
        );
    }

    #[test]
    fn reads_offset_ffff_as_the_last_heart_rate_part() {
        assert_eq!(
            decode_workout_reply(&[0x05, 0x03, 0xFF, 0xFF, 90, 0, 95]),
            Ok(WorkoutReply::HeartRate(WorkoutHeartRatePart {
                id: 3,
                next_offset: None,
                bpm: vec![Some(90), None, Some(95)]
            }))
        );
    }

    #[test]
    fn reads_the_next_offset_big_endian() {
        let reply = decode_workout_reply(&[0x05, 0x03, 0x00, 0x20, 90]);

        assert_eq!(
            reply,
            Ok(WorkoutReply::HeartRate(WorkoutHeartRatePart {
                id: 3,
                next_offset: Some(32),
                bpm: vec![Some(90)]
            }))
        );
    }

    #[test]
    fn rejects_a_heart_rate_part_without_its_offset() {
        assert_eq!(
            decode_workout_reply(&[0x05, 0x03, 0x00]),
            Err(Error::PayloadTooShort {
                length: 3,
                minimum: 4
            })
        );
    }

    #[test]
    fn rejects_an_undocumented_workout_reply() {
        assert_eq!(
            decode_workout_reply(&[0x02, 0x04]),
            Err(Error::UnexpectedSubcommand { subcommand: 2 })
        );
    }

    #[test]
    fn rejects_an_empty_workout_reply() {
        assert_eq!(decode_workout_reply(&[]), Err(Error::EmptyPayload));
    }

    #[test]
    fn builds_the_documented_realtime_query() {
        assert_eq!(
            workout_progress_request(),
            vec![0xFE, 0xEA, 0x10, 0x05, 0x57]
        );
    }

    #[test]
    fn reads_the_running_workout() {
        let payload = [
            0x01, 0x78, 0xD0, 0x07, 0x00, 0x00, 0x58, 0x02, 0x00, 0x00, 0xDC, 0x05, 0x5A, 0x00,
            0x00, 0x6B, 0x0B, 0x6B,
        ];

        assert_eq!(
            decode_workout_progress(&payload),
            Ok(WorkoutProgress {
                state: 1,
                bpm: 120,
                steps: 2_000,
                training_time: 600,
                distance: 1_500,
                calories: 90,
                started_at: EIGHT_AM_IN_INDIA
            })
        );
    }

    #[test]
    fn rejects_a_realtime_reply_shorter_than_18_bytes() {
        assert_eq!(
            decode_workout_progress(&[0x01; 17]),
            Err(Error::PayloadTooShort {
                length: 17,
                minimum: 18
            })
        );
    }
}
