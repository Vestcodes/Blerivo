use super::Error;
use super::fields::{has_field, require_exact_length, require_length, u16_le, u32_le};
use super::history::{get, record_time, set};
use crate::time::UnixSeconds;

const WORKOUT_COUNT: u8 = 0x66;
const WORKOUT_DATA: u8 = 0x67;
const DELETE_WORKOUTS: u8 = 0x68;
const GPS_COUNT: u8 = 0x6A;
const GPS_DATA: u8 = 0x6D;
const QUERY: [u8; 1] = [0x00];
const ALL_RECORDS: [u8; 2] = [0x00, 0x00];
const DELETE_ALL: u8 = 0x00;
const COUNT_LENGTH: usize = 2;
const SHORT_WORKOUT_LENGTH: usize = 23;
const HEART_RATE_OFFSET: usize = 22;
const END_OFFSET: usize = 26;
const DETAILS_FROM_LENGTH: usize = 32;
const SPORT_TYPE_OFFSET: usize = 30;
const PACE_OFFSET: usize = 31;
const SPEED_OFFSET: usize = 35;
const LAP_TIME_OFFSET: usize = 39;
const FIELD_LENGTH: usize = 4;
const SHORT_GPS_POINT_LENGTH: usize = 14;
const TIMED_GPS_POINT_LENGTH: usize = 22;
const INVALID_COORDINATE: u32 = 0x7FFF_FFFF;
const POINT_TIME_OFFSET: usize = 3;
const POINT_DISTANCE_OFFSET: usize = 16;
const TIMED_POINT: PointLayout = PointLayout {
    flags: 7,
    latitude: 8,
    longitude: 12,
    speed: 20,
};
const SHORT_POINT: PointLayout = PointLayout {
    flags: 3,
    latitude: 4,
    longitude: 8,
    speed: 12,
};

/// Where a GPS point form keeps the fields both forms share.
#[derive(Debug, Clone, Copy)]
struct PointLayout {
    flags: usize,
    latitude: usize,
    longitude: usize,
    speed: usize,
}

/// The long workout form's extra fields; pace, speed and lap time have no documented unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutDetails {
    pub sport_type: u8,
    pub pace: u32,
    pub speed: u32,
    pub lap_time: u32,
}

/// One workout; `index` also numbers its GPS track. The short form has no end time or details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Workout {
    pub index: u16,
    pub start: UnixSeconds,
    pub steps: u32,
    pub calories: u32,
    pub distance_metres: u32,
    pub sport_minutes: u32,
    pub average_heart_rate: u32,
    pub end: Option<UnixSeconds>,
    pub details: Option<WorkoutDetails>,
}

/// One track point; coordinates are millionths of a degree, and which direction bit means south or west is undocumented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpsPoint {
    pub track: u8,
    pub index: u16,
    pub at: Option<UnixSeconds>,
    pub direction_bits: u8,
    pub latitude_millionths: Option<u32>,
    pub longitude_millionths: Option<u32>,
    pub distance: Option<u32>,
    pub speed: u16,
}

pub fn workout_count_request() -> Vec<u8> {
    get(WORKOUT_COUNT, &QUERY)
}

pub fn workouts_request() -> Vec<u8> {
    get(WORKOUT_DATA, &ALL_RECORDS)
}

pub fn delete_workouts_request() -> Vec<u8> {
    set(DELETE_WORKOUTS, DELETE_ALL)
}

/// ColorFit Nav and Vision: the number of points in one workout's track.
pub fn gps_count_request(track: u8) -> Vec<u8> {
    get(GPS_COUNT, &[track])
}

pub fn gps_points_request(track: u8) -> Vec<u8> {
    get(GPS_DATA, &[track])
}

pub fn delete_gps_request() -> Vec<u8> {
    set(GPS_COUNT, DELETE_ALL)
}

pub fn decode_workout_count(payload: &[u8]) -> Result<u16, Error> {
    require_exact_length(payload, COUNT_LENGTH)?;
    Ok(u16_le(payload, 0))
}

pub fn decode_gps_count(payload: &[u8]) -> Result<u16, Error> {
    require_length(payload, COUNT_LENGTH)?;
    Ok(u16_le(payload, 0))
}

/// Reads the 23-byte short form or the 30- and 43-byte long forms.
pub fn decode_workout(payload: &[u8]) -> Result<Workout, Error> {
    require_length(payload, SHORT_WORKOUT_LENGTH)?;
    let is_long = payload.len() > SHORT_WORKOUT_LENGTH;
    if is_long {
        require_length(payload, END_OFFSET + FIELD_LENGTH)?;
    }
    let has_details = payload.len() >= DETAILS_FROM_LENGTH;
    if has_details {
        require_length(payload, LAP_TIME_OFFSET + FIELD_LENGTH)?;
    }
    Ok(Workout {
        index: u16_le(payload, 0),
        start: record_time(payload),
        steps: u32_le(payload, 6),
        calories: u32_le(payload, 10),
        distance_metres: u32_le(payload, 14),
        sport_minutes: u32_le(payload, 18),
        average_heart_rate: if is_long {
            u32_le(payload, HEART_RATE_OFFSET)
        } else {
            u32::from(payload[HEART_RATE_OFFSET])
        },
        end: is_long.then(|| UnixSeconds(u32_le(payload, END_OFFSET))),
        details: has_details.then(|| WorkoutDetails {
            sport_type: payload[SPORT_TYPE_OFFSET],
            pace: u32_le(payload, PACE_OFFSET),
            speed: u32_le(payload, SPEED_OFFSET),
            lap_time: u32_le(payload, LAP_TIME_OFFSET),
        }),
    })
}

/// Reads the 22-byte timed form or the 14-byte form without time and distance.
pub fn decode_gps_point(payload: &[u8]) -> Result<GpsPoint, Error> {
    require_length(payload, SHORT_GPS_POINT_LENGTH)?;
    let is_timed = has_field(payload, 0, TIMED_GPS_POINT_LENGTH);
    let layout = if is_timed { TIMED_POINT } else { SHORT_POINT };
    Ok(GpsPoint {
        track: payload[0],
        index: u16_le(payload, 1),
        at: is_timed.then(|| UnixSeconds(u32_le(payload, POINT_TIME_OFFSET))),
        direction_bits: payload[layout.flags],
        latitude_millionths: coordinate(payload, layout.latitude),
        longitude_millionths: coordinate(payload, layout.longitude),
        distance: is_timed.then(|| u32_le(payload, POINT_DISTANCE_OFFSET)),
        speed: u16_le(payload, layout.speed),
    })
}

fn coordinate(payload: &[u8], offset: usize) -> Option<u32> {
    let value = u32_le(payload, offset);
    (value != INVALID_COORDINATE).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_08_00: UnixSeconds = UnixSeconds(1_795_939_200);
    const LONG_WORKOUT: [u8; 43] = [
        0x01, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x88, 0x13, 0x00, 0x00, 0x40, 0x0D, 0x03, 0x00, 0xA0,
        0x0F, 0x00, 0x00, 0x2D, 0x00, 0x00, 0x00, 0x80, 0x00, 0x00, 0x00, 0x0C, 0xE6, 0x0B, 0x6B,
        0x07, 0x68, 0x01, 0x00, 0x00, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];

    #[test]
    fn builds_the_documented_workout_and_gps_requests() {
        let requests = vec![
            workout_count_request(),
            workouts_request(),
            delete_workouts_request(),
            gps_count_request(3),
            gps_points_request(3),
            delete_gps_request(),
        ];

        assert_eq!(
            requests,
            vec![
                vec![0x6F, 0x66, 0x70, 0x01, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x67, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x68, 0x71, 0x01, 0x00, 0x00, 0x8F],
                vec![0x6F, 0x6A, 0x70, 0x01, 0x00, 0x03, 0x8F],
                vec![0x6F, 0x6D, 0x70, 0x01, 0x00, 0x03, 0x8F],
                vec![0x6F, 0x6A, 0x71, 0x01, 0x00, 0x00, 0x8F],
            ]
        );
    }

    #[test]
    fn decodes_a_workout_count() {
        assert_eq!(decode_workout_count(&[0x0C, 0x00]), Ok(12));
    }

    #[test]
    fn rejects_a_workout_count_that_is_not_two_bytes() {
        assert_eq!(
            decode_workout_count(&[0x0C]),
            Err(Error::UnexpectedPayloadLength {
                length: 1,
                expected: 2
            })
        );
    }

    #[test]
    fn decodes_a_gps_point_count() {
        assert_eq!(decode_gps_count(&[0x2C, 0x01]), Ok(300));
    }

    #[test]
    fn rejects_an_empty_gps_point_count() {
        assert_eq!(
            decode_gps_count(&[]),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 2
            })
        );
    }

    #[test]
    fn decodes_the_long_workout_form_with_its_details() {
        assert_eq!(
            decode_workout(&LONG_WORKOUT),
            Ok(Workout {
                index: 1,
                start: NOVEMBER_29_2026_08_00,
                steps: 5_000,
                calories: 200_000,
                distance_metres: 4_000,
                sport_minutes: 45,
                average_heart_rate: 128,
                end: Some(UnixSeconds(1_795_941_900)),
                details: Some(WorkoutDetails {
                    sport_type: 7,
                    pace: 360,
                    speed: 100,
                    lap_time: 0
                })
            })
        );
    }

    #[test]
    fn decodes_the_30_byte_form_without_details() {
        assert_eq!(
            decode_workout(&LONG_WORKOUT[..30]).map(|workout| (workout.end, workout.details)),
            Ok((Some(UnixSeconds(1_795_941_900)), None))
        );
    }

    #[test]
    fn reads_the_short_forms_heart_rate_from_one_byte() {
        let mut short = LONG_WORKOUT[..23].to_vec();
        short[22] = 0x82;

        assert_eq!(
            decode_workout(&short).map(|workout| (workout.average_heart_rate, workout.end)),
            Ok((130, None))
        );
    }

    #[test]
    fn rejects_a_workout_shorter_than_the_short_form() {
        assert_eq!(
            decode_workout(&LONG_WORKOUT[..22]),
            Err(Error::PayloadTooShort {
                length: 22,
                minimum: 23
            })
        );
    }

    #[test]
    fn rejects_a_long_workout_cut_before_its_end_time() {
        assert_eq!(
            decode_workout(&LONG_WORKOUT[..29]),
            Err(Error::PayloadTooShort {
                length: 29,
                minimum: 30
            })
        );
    }

    #[test]
    fn rejects_a_workout_cut_inside_its_details() {
        assert_eq!(
            decode_workout(&LONG_WORKOUT[..42]),
            Err(Error::PayloadTooShort {
                length: 42,
                minimum: 43
            })
        );
    }

    #[test]
    fn decodes_a_timed_gps_point() {
        let payload = [
            0x01, 0x02, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x01, 0x33, 0x9D, 0xB4, 0x01, 0xBF, 0x1D,
            0x9A, 0x04, 0x96, 0x00, 0x00, 0x00, 0x0C, 0x00,
        ];

        assert_eq!(
            decode_gps_point(&payload),
            Ok(GpsPoint {
                track: 1,
                index: 2,
                at: Some(NOVEMBER_29_2026_08_00),
                direction_bits: 0b01,
                latitude_millionths: Some(28_613_939),
                longitude_millionths: Some(77_209_023),
                distance: Some(150),
                speed: 12
            })
        );
    }

    #[test]
    fn decodes_a_short_gps_point_with_an_invalid_latitude() {
        let payload = [
            0x01, 0x03, 0x00, 0x03, 0xFF, 0xFF, 0xFF, 0x7F, 0xBF, 0x1D, 0x9A, 0x04, 0x05, 0x00,
        ];

        assert_eq!(
            decode_gps_point(&payload),
            Ok(GpsPoint {
                track: 1,
                index: 3,
                at: None,
                direction_bits: 0b11,
                latitude_millionths: None,
                longitude_millionths: Some(77_209_023),
                distance: None,
                speed: 5
            })
        );
    }

    #[test]
    fn rejects_a_gps_point_shorter_than_the_short_form() {
        assert_eq!(
            decode_gps_point(&[0; 13]),
            Err(Error::PayloadTooShort {
                length: 13,
                minimum: 14
            })
        );
    }
}
