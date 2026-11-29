use super::bytes::{array_at, byte_at, u16_at, u32_at};
use super::{Error, WatchTime, encode_short_frame};

const WORKOUT_COMMAND: u8 = 0x20;
const COUNT_KEY: u8 = 0x01;
const SIZE_KEY: u8 = 0x02;
const DATA_KEY: u8 = 0x03;
const RECORD_DONE_KEY: u8 = 0x04;
const SYNC_DONE_KEY: u8 = 0x05;
const COMPLETE: u8 = 0x00;
const INCOMPLETE: u8 = 0x01;

const STATUS_OFFSET: usize = 0;
const COUNT_OFFSET: usize = 1;
const SIZE_OFFSET: usize = 1;
const STATUS_OK: u8 = 0;
const PACKET_INDEX_LENGTH: usize = 4;
const FIRST_PACKET_INDEX: u32 = 1;

const SPORT_TYPE_OFFSET: usize = 2;
const START_TIME_OFFSET: usize = 3;
const DURATION_OFFSET: usize = 11;
const LONGITUDE_OFFSET: usize = 15;
const LATITUDE_OFFSET: usize = 19;
const ALTITUDE_OFFSET: usize = 23;
const CALORIES_OFFSET: usize = 27;
const DISTANCE_OFFSET: usize = 31;
const STEPS_OFFSET: usize = 35;
const AVERAGE_HEART_RATE_OFFSET: usize = 39;
const MAX_HEART_RATE_OFFSET: usize = 40;
const MIN_HEART_RATE_OFFSET: usize = 41;
const SPEEDS_OFFSET: usize = 42;
const AVERAGE_PACE_OFFSET: usize = 48;
const MAX_PACE_OFFSET: usize = 50;
const MIN_PACE_OFFSET: usize = 52;
const CADENCE_OFFSET: usize = 54;
const STRIDE_OFFSET: usize = 58;
const WARM_UP_TIME_OFFSET: usize = 75;
const FAT_BURN_TIME_OFFSET: usize = 77;
const AEROBIC_TIME_OFFSET: usize = 79;
const ANAEROBIC_TIME_OFFSET: usize = 81;
const EXTREME_TIME_OFFSET: usize = 83;
const U16_LENGTH: usize = 2;

const DETAIL_ENTRY_LENGTH: usize = 8;
const POSITION: u8 = 1;
const HEART_RATE: u8 = 2;
const FIRST_EVENT: u8 = 3;
const LAST_EVENT: u8 = 4;
const FIRST_PACE: u8 = 5;
const LAST_PACE: u8 = 7;
const ROWING: u8 = 8;

/// A record is read in two parts: the summary, then the GPS and heart-rate detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkoutPart {
    Summary = 1,
    Detail = 2,
}

/// Speeds as sent; the vendor multiplies them by 10 and states no unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeedRange {
    pub raw_average: u16,
    pub raw_max: u16,
    pub raw_min: u16,
}

/// Time in each heart-rate zone; the vendor states no unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneTimes {
    pub warm_up: u16,
    pub fat_burn: u16,
    pub aerobic: u16,
    pub anaerobic: u16,
    pub extreme: u16,
}

/// The base the detail positions add to: inferred millionths of a degree, longitude first; altitude has no unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpsBase {
    pub raw_longitude: i32,
    pub raw_latitude: i32,
    pub raw_altitude: i32,
}

/// `sport_type` is the vendor's sport code. The vendor states no unit for the raw values; NoiseFit reads
/// `raw_duration` as minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutSummary {
    pub sport_type: u8,
    pub started_at: WatchTime,
    pub raw_duration: u32,
    pub gps_base: GpsBase,
    pub raw_calories: u32,
    pub raw_distance: u32,
    pub steps: u32,
    pub average_bpm: u8,
    pub max_bpm: u8,
    pub min_bpm: u8,
    pub speed: SpeedRange,
    pub average_pace_seconds: u16,
    pub raw_max_pace: u16,
    pub raw_min_pace: u16,
    pub raw_cadence: u32,
    pub raw_stride: u32,
    pub zone_times: ZoneTimes,
}

/// What one detail entry carries; the vendor does not tell the event or pace kinds apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkoutDetail {
    /// Deltas added to the running position, starting from the summary's GPS base.
    Position {
        longitude_delta: i16,
        latitude_delta: i16,
        altitude_delta: i16,
    },
    HeartRate {
        bpm: u8,
    },
    Event {
        kind: u8,
        code: u8,
    },
    Pace {
        kind: u8,
        raw_pace: u16,
    },
    Rowing {
        raw_value: u16,
    },
    Unknown {
        kind: u8,
        value: [u8; 6],
    },
}

/// `time_delta` adds to a running time in a unit the vendor does not state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutDetailEntry {
    pub time_delta: u8,
    pub detail: WorkoutDetail,
}

/// Starts the workout sync of V3 watches; the commands go to characteristic 2763.
pub fn workout_count_request() -> Vec<u8> {
    workout_request(COUNT_KEY, &[])
}

pub fn decode_workout_count(payload: &[u8]) -> Result<u8, Error> {
    expect_ok_status(payload)?;
    byte_at(payload, COUNT_OFFSET)
}

/// `index` counts records from 1.
pub fn workout_size_request(index: u8, part: WorkoutPart) -> Vec<u8> {
    workout_request(SIZE_KEY, &[index, part as u8])
}

/// A size of 0 for the detail part means the record has no detail.
pub fn decode_workout_size(payload: &[u8]) -> Result<u32, Error> {
    expect_ok_status(payload)?;
    u32_at(payload, SIZE_OFFSET)
}

/// The watch answers with 21 01 (summary) or 21 02 (detail) frames, then a 20 03 frame.
pub fn workout_data_request(index: u8, part: WorkoutPart) -> Vec<u8> {
    workout_request(DATA_KEY, &[index, part as u8])
}

pub fn workout_record_done_request(index: u8) -> Vec<u8> {
    workout_request(RECORD_DONE_KEY, &[index, COMPLETE])
}

pub fn workout_record_failed_request(index: u8) -> Vec<u8> {
    workout_request(RECORD_DONE_KEY, &[index, INCOMPLETE])
}

/// Ends a sync in which every counted record was read.
pub fn workout_sync_done_request() -> Vec<u8> {
    workout_request(SYNC_DONE_KEY, &[COMPLETE])
}

pub fn workout_sync_incomplete_request() -> Vec<u8> {
    workout_request(SYNC_DONE_KEY, &[INCOMPLETE])
}

fn workout_request(key: u8, payload: &[u8]) -> Vec<u8> {
    encode_short_frame(WORKOUT_COMMAND, key, payload).expect("a workout request fits a frame")
}

fn expect_ok_status(payload: &[u8]) -> Result<(), Error> {
    match byte_at(payload, STATUS_OFFSET)? {
        STATUS_OK => Ok(()),
        status => Err(Error::WorkoutFailed { status }),
    }
}

/// Joins the payloads of the 21 01 or 21 02 frames: a packet index counting from 1, then data, `size` bytes in all.
pub fn join_workout_data(packets: &[Vec<u8>], size: u32) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    for (expected, packet) in (FIRST_PACKET_INDEX..).zip(packets) {
        let actual = u32_at(packet, 0)?;
        if actual != expected {
            return Err(Error::PacketOutOfOrder { expected, actual });
        }
        data.extend_from_slice(&packet[PACKET_INDEX_LENGTH..]);
    }
    let declared = usize::try_from(size).unwrap_or(usize::MAX);
    if data.len() != declared {
        return Err(Error::DataLengthMismatch {
            declared,
            actual: data.len(),
        });
    }
    Ok(data)
}

pub fn decode_workout_summary(data: &[u8]) -> Result<WorkoutSummary, Error> {
    Ok(WorkoutSummary {
        sport_type: byte_at(data, SPORT_TYPE_OFFSET)?,
        started_at: WatchTime(u32_at(data, START_TIME_OFFSET)?),
        raw_duration: u32_at(data, DURATION_OFFSET)?,
        gps_base: GpsBase {
            raw_longitude: i32::from_le_bytes(array_at(data, LONGITUDE_OFFSET)?),
            raw_latitude: i32::from_le_bytes(array_at(data, LATITUDE_OFFSET)?),
            raw_altitude: i32::from_le_bytes(array_at(data, ALTITUDE_OFFSET)?),
        },
        raw_calories: u32_at(data, CALORIES_OFFSET)?,
        raw_distance: u32_at(data, DISTANCE_OFFSET)?,
        steps: u32_at(data, STEPS_OFFSET)?,
        average_bpm: byte_at(data, AVERAGE_HEART_RATE_OFFSET)?,
        max_bpm: byte_at(data, MAX_HEART_RATE_OFFSET)?,
        min_bpm: byte_at(data, MIN_HEART_RATE_OFFSET)?,
        speed: speed_range(data, SPEEDS_OFFSET)?,
        average_pace_seconds: u16_at(data, AVERAGE_PACE_OFFSET)?,
        raw_max_pace: u16_at(data, MAX_PACE_OFFSET)?,
        raw_min_pace: u16_at(data, MIN_PACE_OFFSET)?,
        raw_cadence: u32_at(data, CADENCE_OFFSET)?,
        raw_stride: u32_at(data, STRIDE_OFFSET)?,
        zone_times: ZoneTimes {
            warm_up: u16_at(data, WARM_UP_TIME_OFFSET)?,
            fat_burn: u16_at(data, FAT_BURN_TIME_OFFSET)?,
            aerobic: u16_at(data, AEROBIC_TIME_OFFSET)?,
            anaerobic: u16_at(data, ANAEROBIC_TIME_OFFSET)?,
            extreme: u16_at(data, EXTREME_TIME_OFFSET)?,
        },
    })
}

/// Average, maximum and minimum, each a u16.
pub(super) fn speed_range(data: &[u8], offset: usize) -> Result<SpeedRange, Error> {
    Ok(SpeedRange {
        raw_average: u16_at(data, offset)?,
        raw_max: u16_at(data, offset + U16_LENGTH)?,
        raw_min: u16_at(data, offset + 2 * U16_LENGTH)?,
    })
}

/// Eight-byte entries: kind, time delta, then six bytes read by kind.
pub fn decode_workout_detail(data: &[u8]) -> Result<Vec<WorkoutDetailEntry>, Error> {
    let (entries, rest) = data.as_chunks::<DETAIL_ENTRY_LENGTH>();
    if !rest.is_empty() {
        return Err(Error::InvalidRecordLength {
            length: data.len(),
            record_length: DETAIL_ENTRY_LENGTH,
        });
    }
    Ok(entries.iter().map(detail_entry).collect())
}

fn detail_entry(entry: &[u8; DETAIL_ENTRY_LENGTH]) -> WorkoutDetailEntry {
    let [kind, time_delta, value @ ..] = *entry;
    let [first, second, third, fourth, fifth, sixth] = value;
    let detail = match kind {
        POSITION => WorkoutDetail::Position {
            longitude_delta: i16::from_le_bytes([first, second]),
            latitude_delta: i16::from_le_bytes([third, fourth]),
            altitude_delta: i16::from_le_bytes([fifth, sixth]),
        },
        HEART_RATE => WorkoutDetail::HeartRate { bpm: first },
        FIRST_EVENT..=LAST_EVENT => WorkoutDetail::Event { kind, code: first },
        FIRST_PACE..=LAST_PACE => WorkoutDetail::Pace {
            kind,
            raw_pace: u16::from_le_bytes([first, second]),
        },
        ROWING => WorkoutDetail::Rowing {
            raw_value: u16::from_le_bytes([first, second]),
        },
        _ => WorkoutDetail::Unknown { kind, value },
    };
    WorkoutDetailEntry { time_delta, detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMMARY: [u8; 85] = [
        0x34, 0x12, 0x04, 0x70, 0xCD, 0x0B, 0x6B, 0xAA, 0xAA, 0xAA, 0xAA, 0x2D, 0x00, 0x00, 0x00,
        0x20, 0xFF, 0x9F, 0x04, 0x50, 0xEE, 0xC5, 0x00, 0x98, 0x03, 0x00, 0x00, 0x40, 0x01, 0x00,
        0x00, 0x50, 0x14, 0x00, 0x00, 0xD4, 0x17, 0x00, 0x00, 0x8E, 0xAB, 0x60, 0x5F, 0x00, 0x82,
        0x00, 0x28, 0x00, 0x07, 0x02, 0x7C, 0x01, 0x84, 0x03, 0xA8, 0x00, 0x00, 0x00, 0x52, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x2C, 0x01, 0x84, 0x03, 0xB0, 0x04, 0x2C, 0x01, 0x00, 0x00,
    ];
    const DETAIL: [u8; 48] = [
        0x01, 0x05, 0x88, 0xFF, 0x55, 0x00, 0xFE, 0xFF, //
        0x02, 0x05, 0x96, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x04, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x06, 0x0A, 0x68, 0x01, 0x00, 0x00, 0x00, 0x00, //
        0x08, 0x01, 0x16, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x09, 0x02, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06,
    ];

    fn data_packets() -> Vec<Vec<u8>> {
        vec![
            vec![0x01, 0x00, 0x00, 0x00, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15],
            vec![0x02, 0x00, 0x00, 0x00, 0x16, 0x17, 0x18, 0x19],
        ]
    }

    #[test]
    fn builds_the_documented_workout_requests() {
        let requests = [
            workout_count_request(),
            workout_size_request(1, WorkoutPart::Summary),
            workout_data_request(2, WorkoutPart::Detail),
            workout_record_done_request(1),
            workout_record_failed_request(2),
            workout_sync_done_request(),
            workout_sync_incomplete_request(),
        ];

        assert_eq!(
            requests,
            [
                vec![0x20, 0x01],
                vec![0x20, 0x02, 0x01, 0x01],
                vec![0x20, 0x03, 0x02, 0x02],
                vec![0x20, 0x04, 0x01, 0x00],
                vec![0x20, 0x04, 0x02, 0x01],
                vec![0x20, 0x05, 0x00],
                vec![0x20, 0x05, 0x01],
            ]
        );
    }

    #[test]
    fn reads_the_workout_count() {
        assert_eq!(decode_workout_count(&[0x00, 0x03]), Ok(3));
    }

    #[test]
    fn rejects_a_workout_reply_with_a_status() {
        assert_eq!(
            decode_workout_count(&[0x06, 0x03]),
            Err(Error::WorkoutFailed { status: 6 })
        );
    }

    #[test]
    fn reads_the_size_of_a_record_part() {
        assert_eq!(decode_workout_size(&[0x00, 0x55, 0x00, 0x00, 0x00]), Ok(85));
    }

    #[test]
    fn joins_data_packets_after_their_index() {
        assert_eq!(
            join_workout_data(&data_packets(), 10),
            Ok((0x10..0x1A).collect())
        );
    }

    #[test]
    fn rejects_a_data_packet_out_of_order() {
        let mut packets = data_packets();
        packets.swap(0, 1);

        assert_eq!(
            join_workout_data(&packets, 10),
            Err(Error::PacketOutOfOrder {
                expected: 1,
                actual: 2
            })
        );
    }

    #[test]
    fn rejects_data_shorter_than_its_size() {
        assert_eq!(
            join_workout_data(&data_packets()[..1], 10),
            Err(Error::DataLengthMismatch {
                declared: 10,
                actual: 6
            })
        );
    }

    #[test]
    fn decodes_a_workout_summary() {
        assert_eq!(
            decode_workout_summary(&SUMMARY),
            Ok(WorkoutSummary {
                sport_type: 4,
                started_at: WatchTime(1_795_935_600),
                raw_duration: 45,
                gps_base: GpsBase {
                    raw_longitude: 77_594_400,
                    raw_latitude: 12_971_600,
                    raw_altitude: 920,
                },
                raw_calories: 320,
                raw_distance: 5200,
                steps: 6100,
                average_bpm: 142,
                max_bpm: 171,
                min_bpm: 96,
                speed: SpeedRange {
                    raw_average: 95,
                    raw_max: 130,
                    raw_min: 40,
                },
                average_pace_seconds: 519,
                raw_max_pace: 380,
                raw_min_pace: 900,
                raw_cadence: 168,
                raw_stride: 82,
                zone_times: ZoneTimes {
                    warm_up: 300,
                    fat_burn: 900,
                    aerobic: 1200,
                    anaerobic: 300,
                    extreme: 0,
                },
            })
        );
    }

    #[test]
    fn rejects_a_summary_without_its_last_zone_time() {
        assert_eq!(
            decode_workout_summary(&SUMMARY[..84]),
            Err(Error::PayloadTooShort {
                length: 84,
                needed: 85
            })
        );
    }

    #[test]
    fn decodes_every_kind_of_detail_entry() {
        let details: Vec<WorkoutDetail> = decode_workout_detail(&DETAIL)
            .unwrap()
            .into_iter()
            .map(|entry| entry.detail)
            .collect();

        assert_eq!(
            details,
            vec![
                WorkoutDetail::Position {
                    longitude_delta: -120,
                    latitude_delta: 85,
                    altitude_delta: -2,
                },
                WorkoutDetail::HeartRate { bpm: 150 },
                WorkoutDetail::Event { kind: 4, code: 3 },
                WorkoutDetail::Pace {
                    kind: 6,
                    raw_pace: 360
                },
                WorkoutDetail::Rowing { raw_value: 22 },
                WorkoutDetail::Unknown {
                    kind: 9,
                    value: [1, 2, 3, 4, 5, 6]
                },
            ]
        );
    }

    #[test]
    fn reads_the_first_and_last_event_and_pace_kinds() {
        let edges = [
            [0x03, 0x00, 0x07, 0x00, 0x00, 0x00, 0x00, 0x00],
            [0x05, 0x00, 0x2C, 0x01, 0x00, 0x00, 0x00, 0x00],
            [0x07, 0x00, 0x2C, 0x01, 0x00, 0x00, 0x00, 0x00],
        ];
        let details: Vec<WorkoutDetail> = decode_workout_detail(edges.as_flattened())
            .unwrap()
            .into_iter()
            .map(|entry| entry.detail)
            .collect();

        assert_eq!(
            details,
            vec![
                WorkoutDetail::Event { kind: 3, code: 7 },
                WorkoutDetail::Pace {
                    kind: 5,
                    raw_pace: 300
                },
                WorkoutDetail::Pace {
                    kind: 7,
                    raw_pace: 300
                },
            ]
        );
    }

    #[test]
    fn keeps_the_time_delta_of_each_entry() {
        let deltas: Vec<u8> = decode_workout_detail(&DETAIL)
            .unwrap()
            .iter()
            .map(|entry| entry.time_delta)
            .collect();

        assert_eq!(deltas, vec![5, 5, 0, 10, 1, 2]);
    }

    #[test]
    fn rejects_detail_that_splits_an_entry() {
        assert_eq!(
            decode_workout_detail(&DETAIL[..47]),
            Err(Error::InvalidRecordLength {
                length: 47,
                record_length: 8
            })
        );
    }
}
