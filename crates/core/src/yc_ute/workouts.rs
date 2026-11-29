use std::mem::take;

use super::features::{SPORT_COUNTS, WORKOUT_DETAILS, WORKOUT_EPOCH_END};
use super::frame::{date_time_at, require_length, u16_at, u24_at, u32_at, unexpected};
use super::history::{history_request, midnight, start_bytes};
use super::{Command, Error, FeatureBits};
use crate::time::{LocalDate, LocalDateTime};

const SPORT: u8 = 0xFD;
const SWIM: u8 = 0x4A;
const REQUEST: u8 = 0xFA;
const END: u8 = 0xFD;
const SWIM_REQUEST_TRAILER: u8 = 0x00;
const COUNT_FRAME_LENGTH: usize = 10;
const COUNT_OFFSET: usize = 8;
const PACKET_INDEX_OFFSET: usize = 1;
const PACKET_DATA_OFFSET: usize = 3;
const HEADER_PACKET: u16 = 0;
const SUMMARY_PACKET: u16 = 1;
const ZONES_PACKET: u16 = 2;
const EXTRAS_PACKET: u16 = 3;

const SPORT_TYPE_OFFSET: usize = 3;
const HEART_RATE_COUNT_OFFSET: usize = 4;
const START_OFFSET: usize = 6;
const END_OFFSET: usize = 13;
const DURATION_OFFSET: usize = 17;
const HEADER_LENGTH: usize = 20;

const STEPS_OFFSET: usize = 3;
const SPORT_COUNT_OFFSET: usize = 6;
const CALORIES_OFFSET: usize = 8;
const WHOLE_KM_OFFSET: usize = 10;
const HUNDREDTHS_KM_OFFSET: usize = 11;
const AVERAGE_BPM_OFFSET: usize = 12;
const MAX_BPM_OFFSET: usize = 13;
const MIN_BPM_OFFSET: usize = 14;
const AVERAGE_PACE_OFFSET: usize = 15;
const HEART_RATE_INTERVAL_OFFSET: usize = 17;
const SUMMARY_LENGTH: usize = 18;
const METRES_PER_KM: u32 = 1_000;
const METRES_PER_HUNDREDTH_KM: u32 = 10;
/// Interval bytes from 220 count seconds above 220; lower ones count tens of seconds.
const SECONDS_INTERVAL_BASE: u8 = 220;
const SECONDS_PER_INTERVAL_STEP: u16 = 10;

const WARM_UP_OFFSET: usize = 3;
const FAT_BURNING_OFFSET: usize = 6;
const AEROBIC_OFFSET: usize = 9;
const ANAEROBIC_OFFSET: usize = 12;
const LIMIT_OFFSET: usize = 15;
const AVERAGE_STRIDE_OFFSET: usize = 18;
const MAX_STRIDE_OFFSET: usize = 19;
const ZONES_LENGTH: usize = 20;

const MIN_STRIDE_OFFSET: usize = 3;
const MAX_PACE_OFFSET: usize = 4;
const MIN_PACE_OFFSET: usize = 6;
const DATA_FORMAT_TYPE_OFFSET: usize = 8;
const EXTRAS_LENGTH: usize = 9;
const TRIPPED_COUNT_OFFSET: usize = 9;
const LONGEST_STREAK_OFFSET: usize = 11;
const ROWING_PULLS_OFFSET: usize = 13;
const ROWING_AVERAGE_RATE_OFFSET: usize = 15;
const ROWING_MAX_RATE_OFFSET: usize = 16;
const ROWING_MIN_RATE_OFFSET: usize = 17;
const SWIM_AVERAGE_STROKE_FREQUENCY_OFFSET: usize = 18;
const SWIM_STROKE_FREQUENCY_OFFSET: usize = 19;
const EXTRAS_WITH_COUNTS_LENGTH: usize = 20;

const SWIM_END_MARKER_OFFSET: usize = 2;
const SWIM_START_OFFSET: usize = 3;
const STROKE_COUNT_OFFSET: usize = 10;
const STROKE_FREQUENCY_OFFSET: usize = 12;
const AVERAGE_STROKE_FREQUENCY_OFFSET: usize = 13;
const SWOLF_OFFSET: usize = 14;
const BEST_SWOLF_OFFSET: usize = 16;
const AVERAGE_SWOLF_OFFSET: usize = 18;
const LAPS_OFFSET: usize = 20;
const SWIM_TYPE_OFFSET: usize = 22;
const SWIM_RECORD_LENGTH: usize = 23;

/// One workout; `sport_type` is the vendor's code, kept raw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workout {
    pub sport_type: u8,
    pub heart_rate_count: u16,
    pub starts_at: LocalDateTime,
    pub end: WorkoutEnd,
    pub summary: Option<WorkoutSummary>,
    pub zones: Option<HeartRateZones>,
    pub extras: Option<WorkoutExtras>,
    /// One bpm per `WorkoutSummary::heart_rate_interval_seconds`.
    pub heart_rates: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkoutEnd {
    At(LocalDateTime),
    /// Seconds since 1970 that the vendor renders as a GMT+8 date, and the duration.
    Epoch {
        end_seconds_gmt8: u32,
        duration_seconds: u32,
    },
}

/// Minutes and seconds per distance unit; the unit is not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    pub minutes: u8,
    pub seconds: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutSummary {
    pub steps: u32,
    /// A sport-specific count such as rope skips.
    pub sport_count: u16,
    pub calories_kcal: u16,
    pub distance_metres: u32,
    pub average_bpm: u8,
    pub max_bpm: u8,
    pub min_bpm: u8,
    pub average_pace: Pace,
    pub heart_rate_interval_seconds: u16,
}

/// Time in each heart-rate zone in an unstated unit, and stride in an unstated unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateZones {
    pub warm_up: u32,
    pub fat_burning: u32,
    pub aerobic: u32,
    pub anaerobic: u32,
    pub limit: u32,
    pub average_stride: u8,
    pub max_stride: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutExtras {
    pub min_stride: u8,
    pub max_pace: Pace,
    pub min_pace: Pace,
    pub data_format_type: u8,
    pub counts: Option<SportCounts>,
}

/// Rope, rowing and swim counts in the vendor's raw units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SportCounts {
    pub tripped_count: u16,
    pub longest_streak: u16,
    pub rowing_pulls: u16,
    pub rowing_average_rate: u8,
    pub rowing_max_rate: u8,
    pub rowing_min_rate: u8,
    pub swim_average_stroke_frequency: u8,
    pub swim_stroke_frequency: u8,
}

/// fd fa, with the start date at 00:00 when the watch takes one.
pub fn workout_history_request(features: &FeatureBits, since: LocalDate) -> Command {
    Command::main(history_request(
        features,
        &[SPORT, REQUEST],
        midnight(since),
    ))
}

/// Collects the counted workouts: packets 0000 to 0003 and heart-rate packets, each workout closed by fd fd.
#[derive(Debug)]
pub struct WorkoutSync {
    features: FeatureBits,
    remaining: u16,
    open: Option<Workout>,
    workouts: Vec<Workout>,
}

impl WorkoutSync {
    pub fn new(features: &FeatureBits) -> Self {
        WorkoutSync {
            features: *features,
            remaining: 0,
            open: None,
            workouts: Vec::new(),
        }
    }

    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<Workout>>, Error> {
        match frame {
            [SPORT, REQUEST, ..] if frame.len() == COUNT_FRAME_LENGTH => {
                self.remaining = u16_at(frame, COUNT_OFFSET);
                Ok((self.remaining == 0).then(Vec::new))
            }
            [SPORT, END] | [SPORT, END, _] => self.close_workout(),
            [SPORT, _, _, ..] => {
                self.add_packet(frame)?;
                Ok(None)
            }
            _ => Err(unexpected(frame)),
        }
    }

    fn close_workout(&mut self) -> Result<Option<Vec<Workout>>, Error> {
        let workout = self.open.take().ok_or(Error::ContinuationWithoutStart)?;
        self.workouts.push(workout);
        self.remaining = self.remaining.saturating_sub(1);
        Ok((self.remaining == 0).then(|| take(&mut self.workouts)))
    }

    fn add_packet(&mut self, frame: &[u8]) -> Result<(), Error> {
        let index = u16_at(frame, PACKET_INDEX_OFFSET);
        if index == HEADER_PACKET {
            self.open = Some(workout_header(frame, &self.features)?);
            return Ok(());
        }
        let features = self.features;
        let has_details = features.has(WORKOUT_DETAILS);
        let workout = self.open.as_mut().ok_or(Error::ContinuationWithoutStart)?;
        match index {
            SUMMARY_PACKET => workout.summary = Some(workout_summary(frame)?),
            ZONES_PACKET if has_details => workout.zones = Some(heart_rate_zones(frame)?),
            EXTRAS_PACKET if has_details => {
                workout.extras = Some(workout_extras(frame, &features)?);
            }
            _ => workout
                .heart_rates
                .extend_from_slice(&frame[PACKET_DATA_OFFSET..]),
        }
        Ok(())
    }
}

fn workout_header(frame: &[u8], features: &FeatureBits) -> Result<Workout, Error> {
    require_length(frame, HEADER_LENGTH)?;
    let end = if features.has(WORKOUT_EPOCH_END) {
        WorkoutEnd::Epoch {
            end_seconds_gmt8: u32_at(frame, END_OFFSET),
            duration_seconds: u24_at(frame, DURATION_OFFSET),
        }
    } else {
        WorkoutEnd::At(date_time_at(frame, END_OFFSET))
    };
    Ok(Workout {
        sport_type: frame[SPORT_TYPE_OFFSET],
        heart_rate_count: u16_at(frame, HEART_RATE_COUNT_OFFSET),
        starts_at: date_time_at(frame, START_OFFSET),
        end,
        summary: None,
        zones: None,
        extras: None,
        heart_rates: Vec::new(),
    })
}

fn workout_summary(frame: &[u8]) -> Result<WorkoutSummary, Error> {
    require_length(frame, SUMMARY_LENGTH)?;
    Ok(WorkoutSummary {
        steps: u24_at(frame, STEPS_OFFSET),
        sport_count: u16_at(frame, SPORT_COUNT_OFFSET),
        calories_kcal: u16_at(frame, CALORIES_OFFSET),
        distance_metres: u32::from(frame[WHOLE_KM_OFFSET]) * METRES_PER_KM
            + u32::from(frame[HUNDREDTHS_KM_OFFSET]) * METRES_PER_HUNDREDTH_KM,
        average_bpm: frame[AVERAGE_BPM_OFFSET],
        max_bpm: frame[MAX_BPM_OFFSET],
        min_bpm: frame[MIN_BPM_OFFSET],
        average_pace: pace_at(frame, AVERAGE_PACE_OFFSET),
        heart_rate_interval_seconds: interval_seconds(frame[HEART_RATE_INTERVAL_OFFSET]),
    })
}

fn interval_seconds(code: u8) -> u16 {
    match code.checked_sub(SECONDS_INTERVAL_BASE) {
        Some(seconds) => u16::from(seconds),
        None => u16::from(code) * SECONDS_PER_INTERVAL_STEP,
    }
}

fn heart_rate_zones(frame: &[u8]) -> Result<HeartRateZones, Error> {
    require_length(frame, ZONES_LENGTH)?;
    Ok(HeartRateZones {
        warm_up: u24_at(frame, WARM_UP_OFFSET),
        fat_burning: u24_at(frame, FAT_BURNING_OFFSET),
        aerobic: u24_at(frame, AEROBIC_OFFSET),
        anaerobic: u24_at(frame, ANAEROBIC_OFFSET),
        limit: u24_at(frame, LIMIT_OFFSET),
        average_stride: frame[AVERAGE_STRIDE_OFFSET],
        max_stride: frame[MAX_STRIDE_OFFSET],
    })
}

fn workout_extras(frame: &[u8], features: &FeatureBits) -> Result<WorkoutExtras, Error> {
    require_length(frame, EXTRAS_LENGTH)?;
    let counts = if features.has(SPORT_COUNTS) {
        Some(sport_counts(frame)?)
    } else {
        None
    };
    Ok(WorkoutExtras {
        min_stride: frame[MIN_STRIDE_OFFSET],
        max_pace: pace_at(frame, MAX_PACE_OFFSET),
        min_pace: pace_at(frame, MIN_PACE_OFFSET),
        data_format_type: frame[DATA_FORMAT_TYPE_OFFSET],
        counts,
    })
}

fn sport_counts(frame: &[u8]) -> Result<SportCounts, Error> {
    require_length(frame, EXTRAS_WITH_COUNTS_LENGTH)?;
    Ok(SportCounts {
        tripped_count: u16_at(frame, TRIPPED_COUNT_OFFSET),
        longest_streak: u16_at(frame, LONGEST_STREAK_OFFSET),
        rowing_pulls: u16_at(frame, ROWING_PULLS_OFFSET),
        rowing_average_rate: frame[ROWING_AVERAGE_RATE_OFFSET],
        rowing_max_rate: frame[ROWING_MAX_RATE_OFFSET],
        rowing_min_rate: frame[ROWING_MIN_RATE_OFFSET],
        swim_average_stroke_frequency: frame[SWIM_AVERAGE_STROKE_FREQUENCY_OFFSET],
        swim_stroke_frequency: frame[SWIM_STROKE_FREQUENCY_OFFSET],
    })
}

fn pace_at(frame: &[u8], offset: usize) -> Pace {
    Pace {
        minutes: frame[offset],
        seconds: frame[offset + 1],
    }
}

/// One swim session; the vendor states no units for strokes, SWOLF or laps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwimRecord {
    pub starts_at: LocalDateTime,
    pub stroke_count: u16,
    pub stroke_frequency: u8,
    pub average_stroke_frequency: u8,
    pub swolf: u16,
    pub best_swolf: u16,
    pub average_swolf: u16,
    pub laps: u16,
    pub swim_type: u8,
}

/// For watches with `SWIM_HISTORY`, before the workout request: 4a fa yyyy MM dd HH mm 00.
pub fn swim_history_request(since: LocalDateTime) -> Command {
    let mut bytes = vec![SWIM, REQUEST];
    bytes.extend_from_slice(&start_bytes(since));
    bytes.push(SWIM_REQUEST_TRAILER);
    Command::bulk(bytes)
}

/// Collects one swim session per frame until a frame with fd in byte 2.
#[derive(Debug, Default)]
pub struct SwimSync {
    swims: Vec<SwimRecord>,
}

impl SwimSync {
    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<SwimRecord>>, Error> {
        match frame {
            [SWIM, ..] if frame.get(SWIM_END_MARKER_OFFSET) == Some(&END) => {
                Ok(Some(take(&mut self.swims)))
            }
            [SWIM, ..] => {
                self.swims.push(swim_record(frame)?);
                Ok(None)
            }
            _ => Err(unexpected(frame)),
        }
    }
}

fn swim_record(frame: &[u8]) -> Result<SwimRecord, Error> {
    require_length(frame, SWIM_RECORD_LENGTH)?;
    Ok(SwimRecord {
        starts_at: date_time_at(frame, SWIM_START_OFFSET),
        stroke_count: u16_at(frame, STROKE_COUNT_OFFSET),
        stroke_frequency: frame[STROKE_FREQUENCY_OFFSET],
        average_stroke_frequency: frame[AVERAGE_STROKE_FREQUENCY_OFFSET],
        swolf: u16_at(frame, SWOLF_OFFSET),
        best_swolf: u16_at(frame, BEST_SWOLF_OFFSET),
        average_swolf: u16_at(frame, AVERAGE_SWOLF_OFFSET),
        laps: u16_at(frame, LAPS_OFFSET),
        swim_type: frame[SWIM_TYPE_OFFSET],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yc_ute::features::DATED_HISTORY;

    const COUNT_ONE: [u8; 10] = [0xFD, 0xFA, 0, 0, 0, 0, 0, 0, 0x00, 0x01];
    const HEADER: [u8; 20] = [
        0xFD, 0x00, 0x00, 0x09, 0x00, 0x03, 0x07, 0xEA, 0x0B, 0x1D, 0x06, 0x1E, 0x00, 0x07, 0xEA,
        0x0B, 0x1D, 0x07, 0x0F, 0x1E,
    ];
    const SUMMARY: [u8; 18] = [
        0xFD, 0x00, 0x01, 0x00, 0x10, 0xE1, 0x00, 0x00, 0x00, 0xD2, 0x03, 0x2D, 0x6E, 0x96, 0x50,
        0x08, 0x1E, 0x06,
    ];
    const END_FRAME: [u8; 2] = [0xFD, 0xFD];
    const SIX_THIRTY: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 6,
        minute: 30,
        second: 0,
    };

    fn workouts(features: &[crate::yc_ute::FeatureBit], frames: &[&[u8]]) -> Vec<Workout> {
        let mut sync = WorkoutSync::new(&FeatureBits::with(features));
        frames
            .iter()
            .find_map(|frame| sync.push(frame).unwrap())
            .unwrap()
    }

    #[test]
    fn requests_workouts_from_midnight_of_the_start_date() {
        let features = FeatureBits::with(&[DATED_HISTORY]);
        let since = LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        };

        assert_eq!(
            workout_history_request(&features, since),
            Command::main(vec![0xFD, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x00, 0x00])
        );
    }

    #[test]
    fn ends_at_once_when_the_watch_counts_no_workouts() {
        let mut sync = WorkoutSync::new(&FeatureBits::default());

        assert_eq!(
            sync.push(&[0xFD, 0xFA, 0, 0, 0, 0, 0, 0, 0, 0]),
            Ok(Some(vec![]))
        );
    }

    #[test]
    fn assembles_a_workout_from_its_header_summary_and_heart_rate_packets() {
        let heart_rates = [0xFD, 0x00, 0x02, 100, 105, 110];

        assert_eq!(
            workouts(
                &[],
                &[&COUNT_ONE, &HEADER, &SUMMARY, &heart_rates, &END_FRAME]
            ),
            vec![Workout {
                sport_type: 9,
                heart_rate_count: 3,
                starts_at: SIX_THIRTY,
                end: WorkoutEnd::At(LocalDateTime {
                    hour: 7,
                    minute: 15,
                    second: 30,
                    ..SIX_THIRTY
                }),
                summary: Some(WorkoutSummary {
                    steps: 4_321,
                    sport_count: 0,
                    calories_kcal: 210,
                    distance_metres: 3_450,
                    average_bpm: 110,
                    max_bpm: 150,
                    min_bpm: 80,
                    average_pace: Pace {
                        minutes: 8,
                        seconds: 30
                    },
                    heart_rate_interval_seconds: 60,
                }),
                zones: None,
                extras: None,
                heart_rates: vec![100, 105, 110],
            }]
        );
    }

    #[test]
    fn reads_the_epoch_end_and_duration_with_its_feature_bit() {
        let mut header = HEADER;
        header[13..].copy_from_slice(&[0x6A, 0x2B, 0x3C, 0x4D, 0x00, 0x0A, 0xAA]);

        assert_eq!(
            workouts(&[WORKOUT_EPOCH_END], &[&COUNT_ONE, &header, &END_FRAME])[0].end,
            WorkoutEnd::Epoch {
                end_seconds_gmt8: 0x6A2B_3C4D,
                duration_seconds: 2_730
            }
        );
    }

    #[test]
    fn reads_an_interval_byte_of_220_as_seconds_above_220() {
        let mut summary = SUMMARY;
        summary[17] = 220;
        let workout = &workouts(&[], &[&COUNT_ONE, &HEADER, &summary, &END_FRAME])[0];

        assert_eq!(
            workout
                .summary
                .map(|summary| summary.heart_rate_interval_seconds),
            Some(0)
        );
    }

    #[test]
    fn reads_zones_and_extras_with_the_details_bit() {
        let zones = [
            0xFD, 0x00, 0x02, 0x00, 0x00, 0x3C, 0x00, 0x00, 0x78, 0x00, 0x01, 0x2C, 0x00, 0x00,
            0x2D, 0x00, 0x00, 0x0A, 0x46, 0x5A,
        ];
        let extras = [0xFD, 0x00, 0x03, 0x32, 0x06, 0x0A, 0x0C, 0x05, 0x01];
        let workout = &workouts(
            &[WORKOUT_DETAILS],
            &[&COUNT_ONE, &HEADER, &zones, &extras, &END_FRAME],
        )[0];

        assert_eq!(
            (workout.zones, workout.extras),
            (
                Some(HeartRateZones {
                    warm_up: 60,
                    fat_burning: 120,
                    aerobic: 300,
                    anaerobic: 45,
                    limit: 10,
                    average_stride: 70,
                    max_stride: 90
                }),
                Some(WorkoutExtras {
                    min_stride: 50,
                    max_pace: Pace {
                        minutes: 6,
                        seconds: 10
                    },
                    min_pace: Pace {
                        minutes: 12,
                        seconds: 5
                    },
                    data_format_type: 1,
                    counts: None
                })
            )
        );
    }

    #[test]
    fn reads_sport_counts_in_the_extras_with_their_feature_bit() {
        let extras = [
            0xFD, 0x00, 0x03, 0x32, 0x06, 0x0A, 0x0C, 0x05, 0x01, 0x00, 0x03, 0x00, 0x78, 0x00,
            0xFA, 0x16, 0x1E, 0x0F, 0x28, 0x2D,
        ];
        let workout = &workouts(
            &[WORKOUT_DETAILS, SPORT_COUNTS],
            &[&COUNT_ONE, &HEADER, &extras, &END_FRAME],
        )[0];

        assert_eq!(
            workout.extras.and_then(|extras| extras.counts),
            Some(SportCounts {
                tripped_count: 3,
                longest_streak: 120,
                rowing_pulls: 250,
                rowing_average_rate: 22,
                rowing_max_rate: 30,
                rowing_min_rate: 15,
                swim_average_stroke_frequency: 40,
                swim_stroke_frequency: 45
            })
        );
    }

    #[test]
    fn waits_for_every_counted_workout() {
        let mut sync = WorkoutSync::new(&FeatureBits::default());
        let mut count_two = COUNT_ONE;
        count_two[9] = 2;
        for frame in [&count_two[..], &HEADER] {
            sync.push(frame).unwrap();
        }

        assert_eq!(sync.push(&END_FRAME), Ok(None));
    }

    #[test]
    fn rejects_a_packet_before_any_header() {
        let mut sync = WorkoutSync::new(&FeatureBits::default());

        assert_eq!(sync.push(&SUMMARY), Err(Error::ContinuationWithoutStart));
    }

    #[test]
    fn rejects_an_end_frame_without_an_open_workout() {
        let mut sync = WorkoutSync::new(&FeatureBits::default());

        assert_eq!(sync.push(&END_FRAME), Err(Error::ContinuationWithoutStart));
    }

    #[test]
    fn rejects_a_short_header() {
        let mut sync = WorkoutSync::new(&FeatureBits::default());

        assert_eq!(
            sync.push(&HEADER[..19]),
            Err(Error::FrameTooShort {
                length: 19,
                minimum: 20
            })
        );
    }

    #[test]
    fn rejects_a_frame_from_another_command() {
        let mut sync = WorkoutSync::new(&FeatureBits::default());

        assert_eq!(
            sync.push(&[0xB2, 0xFD]),
            Err(Error::UnexpectedFrame {
                frame: vec![0xB2, 0xFD]
            })
        );
    }

    #[test]
    fn requests_swims_on_the_bulk_channel_with_the_start_time() {
        assert_eq!(
            swim_history_request(SIX_THIRTY),
            Command::bulk(vec![0x4A, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x06, 0x1E, 0x00])
        );
    }

    #[test]
    fn collects_swim_sessions_until_byte_2_is_fd() {
        let record = [
            0x4A, 0x00, 0x00, 0x07, 0xEA, 0x0B, 0x1D, 0x06, 0x1E, 0x00, 0x03, 0x20, 0x1E, 0x1C,
            0x00, 0x2D, 0x00, 0x26, 0x00, 0x2A, 0x00, 0x10, 0x01,
        ];
        let mut sync = SwimSync::default();
        sync.push(&record).unwrap();

        assert_eq!(
            sync.push(&[0x4A, 0x00, 0xFD]),
            Ok(Some(vec![SwimRecord {
                starts_at: SIX_THIRTY,
                stroke_count: 800,
                stroke_frequency: 30,
                average_stroke_frequency: 28,
                swolf: 45,
                best_swolf: 38,
                average_swolf: 42,
                laps: 16,
                swim_type: 1
            }]))
        );
    }

    #[test]
    fn rejects_a_short_swim_record() {
        let mut sync = SwimSync::default();

        assert_eq!(
            sync.push(&[0x4A, 0x00, 0x00]),
            Err(Error::FrameTooShort {
                length: 3,
                minimum: 23
            })
        );
    }
}
