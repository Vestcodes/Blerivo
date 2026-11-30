use std::mem::take;

use super::features::{EB_STEPS_AND_EC_SLEEP, STEP_RUN_WALK};
use super::frame::{date_at, u16_at, u24_at, unexpected};
use super::history::{history_request, midnight};
use super::{Command, Error, FeatureBits};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, SlotReading, joules_from_calories, slot_samples,
};
use crate::time::{LocalDate, LocalDay, MinuteOfDay, UtcOffset};

const B2_STEPS: u8 = 0xB2;
const B2_CURRENT_HOUR: u8 = 0xB1;
const EB_STEPS: u8 = 0xEB;
const EB_HISTORY: u8 = 0x02;
const EB_CURRENT_HOUR: u8 = 0x01;
const REQUEST: u8 = 0xFA;
const END: u8 = 0xFD;
const B2_RECORD_LENGTH: usize = 8;
const B2_RUN_WALK_RECORD_LENGTH: usize = 18;
const EB_RECORD_LENGTH: usize = 14;
const B2_DATE_OFFSET: usize = 1;
const B2_HOUR_OFFSET: usize = 5;
const B2_STEPS_OFFSET: usize = 6;
const RUN_OFFSET: usize = 8;
const WALK_OFFSET: usize = 13;
const EB_DATE_OFFSET: usize = 2;
const EB_HOUR_OFFSET: usize = 6;
const EB_STEPS_OFFSET: usize = 7;
const EB_DISTANCE_OFFSET: usize = 9;
const EB_CALORIES_OFFSET: usize = 11;
const MINUTES_PER_HOUR: u16 = 60;
/// The vendor skips B2 records whose year renders as 000x, an unset date.
const FIRST_SET_YEAR: u16 = 10;

/// The hourly step layout the feature bits pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepFormat {
    /// b2 records of 8 bytes: steps only.
    B2,
    /// b2 records of 18 bytes that split the hour into a run and a walk.
    B2RunWalk,
    /// eb 02 records with distance and calories measured by the watch.
    Eb,
}

impl From<&FeatureBits> for StepFormat {
    fn from(features: &FeatureBits) -> Self {
        if features.has(EB_STEPS_AND_EC_SLEEP) {
            StepFormat::Eb
        } else if features.has(STEP_RUN_WALK) {
            StepFormat::B2RunWalk
        } else {
            StepFormat::B2
        }
    }
}

impl StepFormat {
    fn end_frame(self) -> &'static [u8] {
        match self {
            StepFormat::Eb => &[EB_STEPS, EB_HISTORY, END],
            StepFormat::B2 | StepFormat::B2RunWalk => &[B2_STEPS, END],
        }
    }

    fn decode_record(self, frame: &[u8]) -> Result<Option<HourSteps>, Error> {
        match (self, frame) {
            (StepFormat::B2, [B2_STEPS, ..]) if frame.len() == B2_RECORD_LENGTH => {
                Ok(b2_record(frame, StepDetail::StepsOnly))
            }
            (StepFormat::B2RunWalk, [B2_STEPS, ..]) if frame.len() == B2_RUN_WALK_RECORD_LENGTH => {
                Ok(b2_record(frame, run_walk_detail(frame)))
            }
            (StepFormat::Eb, [EB_STEPS, EB_HISTORY, ..]) if frame.len() == EB_RECORD_LENGTH => {
                Ok(Some(eb_record(frame)))
            }
            _ => Err(unexpected(frame)),
        }
    }
}

impl StepFormat {
    /// The watch's unasked update of the current hour, in the layout of this format's history records.
    pub(super) fn decode_current_hour(self, frame: &[u8]) -> Option<HourSteps> {
        match (self, frame) {
            (StepFormat::B2, [B2_CURRENT_HOUR, ..]) if frame.len() == B2_RECORD_LENGTH => {
                b2_record(frame, StepDetail::StepsOnly)
            }
            (StepFormat::B2RunWalk, [B2_CURRENT_HOUR, ..])
                if frame.len() == B2_RUN_WALK_RECORD_LENGTH =>
            {
                b2_record(frame, run_walk_detail(frame))
            }
            (StepFormat::Eb, [EB_STEPS, EB_CURRENT_HOUR, ..])
                if frame.len() == EB_RECORD_LENGTH =>
            {
                Some(eb_record(frame))
            }
            _ => None,
        }
    }
}

/// Steps counted in one local hour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HourSteps {
    pub date: LocalDate,
    pub hour: u8,
    pub steps: u16,
    pub detail: StepDetail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepDetail {
    StepsOnly,
    RunWalk {
        run: StepBout,
        walk: StepBout,
    },
    /// Energy in calories, a thousandth of a kcal.
    Measured {
        distance_metres: u16,
        calories_cal: u32,
    },
}

/// A run or walk within the hour; minutes count from the start of the hour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepBout {
    pub start_minute: u8,
    pub end_minute: u8,
    pub minutes: u8,
    pub steps: u16,
}

/// b2 fa, with the start date at 00:00 when the watch takes one; eb 02 fa takes no date.
pub fn step_history_request(features: &FeatureBits, since: LocalDate) -> Command {
    match StepFormat::from(features) {
        StepFormat::Eb => Command::bulk(vec![EB_STEPS, EB_HISTORY, REQUEST]),
        StepFormat::B2 | StepFormat::B2RunWalk => Command::main(history_request(
            features,
            &[B2_STEPS, REQUEST],
            midnight(since),
        )),
    }
}

/// Collects hour records until the end frame.
#[derive(Debug)]
pub struct StepSync {
    format: StepFormat,
    hours: Vec<HourSteps>,
}

impl StepSync {
    pub fn new(features: &FeatureBits) -> Self {
        StepSync {
            format: StepFormat::from(features),
            hours: Vec::new(),
        }
    }

    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<HourSteps>>, Error> {
        if frame.starts_with(self.format.end_frame()) {
            return Ok(Some(take(&mut self.hours)));
        }
        if let Some(hour) = self.format.decode_record(frame)? {
            self.hours.push(hour);
        }
        Ok(None)
    }
}

/// Each hour becomes one 60-minute sample of steps, plus its distance and energy when the watch measures them.
pub fn step_samples(
    hours: &[HourSteps],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    hours
        .iter()
        .map(|hour| {
            let local_day = LocalDay {
                date: hour.date,
                offset,
            };
            slot_samples(local_day, &hour.slots(), MINUTES_PER_HOUR)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|samples| samples.concat())
}

/// One reading of an hour, placed at the hour's start.
struct HourSlot {
    starts_at: MinuteOfDay,
    measurement: Measurement,
}

impl SlotReading for HourSlot {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        self.measurement
    }
}

impl HourSteps {
    fn slots(&self) -> Vec<HourSlot> {
        let mut measurements = vec![Measurement::StepCount(u32::from(self.steps))];
        if let StepDetail::Measured {
            distance_metres,
            calories_cal,
        } = self.detail
        {
            measurements.push(Measurement::Distance {
                meters: u32::from(distance_metres),
            });
            measurements.push(Measurement::ActiveEnergy {
                joules: joules_from_calories(calories_cal),
            });
        }
        measurements
            .into_iter()
            .map(|measurement| HourSlot {
                starts_at: MinuteOfDay::at(u16::from(self.hour), 0),
                measurement,
            })
            .collect()
    }
}

fn b2_record(frame: &[u8], detail: StepDetail) -> Option<HourSteps> {
    let date = date_at(frame, B2_DATE_OFFSET);
    (date.year >= FIRST_SET_YEAR).then_some(HourSteps {
        date,
        hour: frame[B2_HOUR_OFFSET],
        steps: u16_at(frame, B2_STEPS_OFFSET),
        detail,
    })
}

fn run_walk_detail(frame: &[u8]) -> StepDetail {
    StepDetail::RunWalk {
        run: bout_at(frame, RUN_OFFSET),
        walk: bout_at(frame, WALK_OFFSET),
    }
}

/// start minute, end minute, minutes, steps (u16).
fn bout_at(frame: &[u8], offset: usize) -> StepBout {
    StepBout {
        start_minute: frame[offset],
        end_minute: frame[offset + 1],
        minutes: frame[offset + 2],
        steps: u16_at(frame, offset + 3),
    }
}

fn eb_record(frame: &[u8]) -> HourSteps {
    HourSteps {
        date: date_at(frame, EB_DATE_OFFSET),
        hour: frame[EB_HOUR_OFFSET],
        steps: u16_at(frame, EB_STEPS_OFFSET),
        detail: StepDetail::Measured {
            distance_metres: u16_at(frame, EB_DISTANCE_OFFSET),
            calories_cal: u24_at(frame, EB_CALORIES_OFFSET),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;
    use crate::yc_ute::features::DATED_HISTORY;

    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };
    const B2_RECORD: [u8; 8] = [0xB2, 0x07, 0xEA, 0x0B, 0x1D, 0x08, 0x04, 0xD2];

    fn sync(features: &[crate::yc_ute::FeatureBit], frames: &[&[u8]]) -> Vec<HourSteps> {
        let mut sync = StepSync::new(&FeatureBits::with(features));
        frames
            .iter()
            .find_map(|frame| sync.push(frame).unwrap())
            .unwrap()
    }

    #[test]
    fn picks_the_step_format_from_the_feature_bits() {
        let formats = [
            FeatureBits::default(),
            FeatureBits::with(&[STEP_RUN_WALK]),
            FeatureBits::with(&[STEP_RUN_WALK, EB_STEPS_AND_EC_SLEEP]),
        ]
        .map(|features| StepFormat::from(&features));

        assert_eq!(
            formats,
            [StepFormat::B2, StepFormat::B2RunWalk, StepFormat::Eb]
        );
    }

    #[test]
    fn requests_b2_steps_without_a_date() {
        let command = step_history_request(&FeatureBits::default(), NOVEMBER_29_2026);

        assert_eq!(command, Command::main(vec![0xB2, 0xFA]));
    }

    #[test]
    fn requests_b2_steps_from_midnight_of_the_start_date() {
        let features = FeatureBits::with(&[DATED_HISTORY]);

        assert_eq!(
            step_history_request(&features, NOVEMBER_29_2026),
            Command::main(vec![0xB2, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x00, 0x00])
        );
    }

    #[test]
    fn requests_eb_steps_on_the_bulk_channel_without_a_date() {
        let features = FeatureBits::with(&[DATED_HISTORY, EB_STEPS_AND_EC_SLEEP]);

        assert_eq!(
            step_history_request(&features, NOVEMBER_29_2026),
            Command::bulk(vec![0xEB, 0x02, 0xFA])
        );
    }

    #[test]
    fn collects_b2_hours_until_the_end_frame() {
        assert_eq!(
            sync(&[], &[&B2_RECORD, &[0xB2, 0xFD]]),
            vec![HourSteps {
                date: NOVEMBER_29_2026,
                hour: 8,
                steps: 1_234,
                detail: StepDetail::StepsOnly
            }]
        );
    }

    #[test]
    fn ends_b2_steps_on_an_end_frame_with_a_trailing_byte() {
        assert_eq!(
            sync(&[], &[&B2_RECORD, &[0xB2, 0xFD, 0x00]]),
            vec![HourSteps {
                date: NOVEMBER_29_2026,
                hour: 8,
                steps: 1_234,
                detail: StepDetail::StepsOnly
            }]
        );
    }

    #[test]
    fn splits_an_18_byte_b2_hour_into_a_run_and_a_walk() {
        let record = [
            0xB2, 0x07, 0xEA, 0x0B, 0x1D, 0x08, 0x04, 0xD2, 0x05, 0x14, 0x0F, 0x01, 0xF4, 0x1E,
            0x37, 0x19, 0x02, 0xDE,
        ];

        assert_eq!(
            sync(&[STEP_RUN_WALK], &[&record, &[0xB2, 0xFD]])[0].detail,
            StepDetail::RunWalk {
                run: StepBout {
                    start_minute: 5,
                    end_minute: 20,
                    minutes: 15,
                    steps: 500
                },
                walk: StepBout {
                    start_minute: 30,
                    end_minute: 55,
                    minutes: 25,
                    steps: 734
                },
            }
        );
    }

    #[test]
    fn reads_eb_distance_in_metres_and_energy_in_calories() {
        let record = [
            0xEB, 0x02, 0x07, 0xEA, 0x0B, 0x1D, 0x08, 0x04, 0xD2, 0x03, 0xE8, 0x01, 0x86, 0xA0,
        ];

        assert_eq!(
            sync(&[EB_STEPS_AND_EC_SLEEP], &[&record, &[0xEB, 0x02, 0xFD]]),
            vec![HourSteps {
                date: NOVEMBER_29_2026,
                hour: 8,
                steps: 1_234,
                detail: StepDetail::Measured {
                    distance_metres: 1_000,
                    calories_cal: 100_000
                }
            }]
        );
    }

    #[test]
    fn skips_a_b2_hour_with_an_unset_year() {
        let unset = [0xB2, 0x00, 0x09, 0x0B, 0x1D, 0x08, 0x04, 0xD2];

        assert_eq!(sync(&[], &[&unset, &[0xB2, 0xFD]]), vec![]);
    }

    #[test]
    fn rejects_a_b2_hour_of_the_other_layout() {
        let mut sync = StepSync::new(&FeatureBits::with(&[STEP_RUN_WALK]));

        assert_eq!(
            sync.push(&B2_RECORD),
            Err(Error::UnexpectedFrame {
                frame: B2_RECORD.to_vec()
            })
        );
    }

    #[test]
    fn turns_each_hour_into_a_one_hour_step_sample() {
        let hour = HourSteps {
            date: NOVEMBER_29_2026,
            hour: 8,
            steps: 1_234,
            detail: StepDetail::StepsOnly,
        };

        assert_eq!(
            step_samples(&[hour], UtcOffset { minutes: 330 }),
            Ok(vec![Sample {
                start: crate::time::UnixSeconds(1_795_919_400),
                end: crate::time::UnixSeconds(1_795_923_000),
                measurement: crate::readings::Measurement::StepCount(1_234),
            }])
        );
    }

    fn measured_hour() -> HourSteps {
        HourSteps {
            date: NOVEMBER_29_2026,
            hour: 8,
            steps: 1_234,
            detail: StepDetail::Measured {
                distance_metres: 1_000,
                calories_cal: 100_500,
            },
        }
    }

    #[test]
    fn adds_the_watchs_distance_and_rounded_energy_to_an_eb_hour() {
        let measurements = step_samples(&[measured_hour()], UtcOffset { minutes: 330 })
            .map(|samples| samples.iter().map(|sample| sample.measurement).collect());

        assert_eq!(
            measurements,
            Ok(vec![
                Measurement::StepCount(1_234),
                Measurement::Distance { meters: 1_000 },
                Measurement::ActiveEnergy { joules: 420492 },
            ])
        );
    }

    #[test]
    fn places_distance_and_energy_in_the_hour_of_the_steps() {
        let hour_of_steps = (UnixSeconds(1_795_919_400), UnixSeconds(1_795_923_000));
        let spans = step_samples(&[measured_hour()], UtcOffset { minutes: 330 }).map(|samples| {
            samples
                .iter()
                .map(|sample| (sample.start, sample.end))
                .collect()
        });

        assert_eq!(spans, Ok(vec![hour_of_steps; 3]));
    }
}
