use super::history::{GPS_TRACK, History};
use crate::jstyle::{Error, HistoryBatch, decode_history};
use crate::time::LocalDateTime;

const WORKOUT_VALUES_LENGTH: usize = 16;
const GPS_VALUES_LENGTH: usize = 50;
const FLOAT_PAIR_LENGTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sport {
    Walk,
    Run,
    Cycle,
    Badminton,
    Football,
    Tennis,
    Yoga,
    Meditation,
    Dance,
    Basketball,
    Hiking,
    Workout,
    Other(u8),
}

impl From<u8> for Sport {
    fn from(code: u8) -> Self {
        match code {
            0 => Sport::Walk,
            1 => Sport::Run,
            2 => Sport::Cycle,
            3 => Sport::Badminton,
            4 => Sport::Football,
            5 => Sport::Tennis,
            6 => Sport::Yoga,
            7 => Sport::Meditation,
            8 => Sport::Dance,
            9 => Sport::Basketball,
            10 => Sport::Hiking,
            11 => Sport::Workout,
            other => Sport::Other(other),
        }
    }
}

/// One workout from `starts_at`, ending `duration_seconds` later; the vendor states no unit for the pace parts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkoutRecord {
    pub starts_at: LocalDateTime,
    pub sport: Sport,
    pub average_bpm: u8,
    pub duration_seconds: u16,
    pub steps: u16,
    pub pace_minutes: u8,
    pub pace_seconds: u8,
    pub calories_kcal: f32,
    pub distance_km: f32,
}

/// Six positions logged from `starts_at`; the interval between them is not documented.
#[derive(Debug, Clone, PartialEq)]
pub struct GpsTrackRecord {
    pub starts_at: LocalDateTime,
    pub points: Vec<GpsPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpsPoint {
    pub latitude_degrees: f32,
    pub longitude_degrees: f32,
}

pub fn decode_workouts(notification: &[u8]) -> Result<HistoryBatch<WorkoutRecord>, Error> {
    decode_history(notification, History::Workouts as u8, workout_record)
}

fn workout_record(
    starts_at: LocalDateTime,
    values: [u8; WORKOUT_VALUES_LENGTH],
) -> Result<WorkoutRecord, Error> {
    let [
        sport,
        average_bpm,
        duration_low,
        duration_high,
        steps_low,
        steps_high,
        pace_minutes,
        pace_seconds,
        floats @ ..,
    ] = values;
    let (calories_kcal, distance_km) = float_pair(floats);
    Ok(WorkoutRecord {
        starts_at,
        sport: Sport::from(sport),
        average_bpm,
        duration_seconds: u16::from_le_bytes([duration_low, duration_high]),
        steps: u16::from_le_bytes([steps_low, steps_high]),
        pace_minutes,
        pace_seconds,
        calories_kcal,
        distance_km,
    })
}

pub fn decode_gps_track(notification: &[u8]) -> Result<HistoryBatch<GpsTrackRecord>, Error> {
    decode_history(notification, GPS_TRACK, gps_track_record)
}

/// The two bytes after the six points are not read.
fn gps_track_record(
    starts_at: LocalDateTime,
    values: [u8; GPS_VALUES_LENGTH],
) -> Result<GpsTrackRecord, Error> {
    let [points @ .., _, _] = values;
    let (points, _) = points.as_chunks::<FLOAT_PAIR_LENGTH>();
    Ok(GpsTrackRecord {
        starts_at,
        points: points
            .iter()
            .map(|&point| {
                let (latitude_degrees, longitude_degrees) = float_pair(point);
                GpsPoint {
                    latitude_degrees,
                    longitude_degrees,
                }
            })
            .collect(),
    })
}

/// Two little-endian IEEE-754 floats.
fn float_pair(bytes: [u8; FLOAT_PAIR_LENGTH]) -> (f32, f32) {
    let [first @ .., _, _, _, _] = bytes;
    let [_, _, _, _, second @ ..] = bytes;
    (f32::from_le_bytes(first), f32::from_le_bytes(second))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALF_PAST_SIX: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 6,
        minute: 30,
        second: 0,
    };

    #[test]
    fn decodes_a_workout_summary() {
        let record = [
            0x5C, 0x07, 0x00, 0x26, 0x11, 0x29, 0x06, 0x30, 0x00, 0x01, 0x8C, 0x08, 0x07, 0xA0,
            0x0F, 0x06, 0x1E, 0x00, 0x00, 0xF7, 0x42, 0x00, 0x00, 0xA8, 0x40,
        ];

        assert_eq!(
            decode_workouts(&record).map(|batch| batch.records),
            Ok(vec![WorkoutRecord {
                starts_at: HALF_PAST_SIX,
                sport: Sport::Run,
                average_bpm: 140,
                duration_seconds: 1_800,
                steps: 4_000,
                pace_minutes: 6,
                pace_seconds: 30,
                calories_kcal: 123.5,
                distance_km: 5.25,
            }])
        );
    }

    #[test]
    fn maps_every_documented_sport_code() {
        let sports: Vec<Sport> = (0..=11).map(Sport::from).collect();

        assert_eq!(
            sports,
            vec![
                Sport::Walk,
                Sport::Run,
                Sport::Cycle,
                Sport::Badminton,
                Sport::Football,
                Sport::Tennis,
                Sport::Yoga,
                Sport::Meditation,
                Sport::Dance,
                Sport::Basketball,
                Sport::Hiking,
                Sport::Workout
            ]
        );
    }

    #[test]
    fn keeps_an_undocumented_sport_code() {
        assert_eq!(Sport::from(12), Sport::Other(12));
    }

    #[test]
    fn decodes_six_gps_points_in_order() {
        let record = [
            0x5A, 0x08, 0x00, 0x26, 0x11, 0x29, 0x06, 0x30, 0x00, 0x00, 0x00, 0x48, 0x41, 0x00,
            0x80, 0x9A, 0x42, 0x00, 0x00, 0x4C, 0x41, 0x00, 0xC0, 0x9A, 0x42, 0x00, 0x00, 0x50,
            0x41, 0x00, 0x00, 0x9B, 0x42, 0x00, 0x00, 0x54, 0x41, 0x00, 0x40, 0x9B, 0x42, 0x00,
            0x00, 0x58, 0x41, 0x00, 0x80, 0x9B, 0x42, 0x00, 0x00, 0x5C, 0x41, 0x00, 0xC0, 0x9B,
            0x42, 0x00, 0x00,
        ];
        let point = |latitude_degrees, longitude_degrees| GpsPoint {
            latitude_degrees,
            longitude_degrees,
        };

        assert_eq!(
            decode_gps_track(&record).map(|batch| batch.records),
            Ok(vec![GpsTrackRecord {
                starts_at: HALF_PAST_SIX,
                points: vec![
                    point(12.5, 77.25),
                    point(12.75, 77.375),
                    point(13.0, 77.5),
                    point(13.25, 77.625),
                    point(13.5, 77.75),
                    point(13.75, 77.875),
                ],
            }])
        );
    }
}
