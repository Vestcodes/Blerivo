use super::Error;
use super::bytes::{array_at, byte_at, date_at, date_time_at, items_at, u16_at, u32_at};
use crate::readings::{InstantOutOfRange, Measurement, Sample, joules_from_kilocalories};
use crate::time::{LocalDate, LocalDateTime, LocalDay, UnixSeconds, UtcOffset};

const VERSION_OFFSET: usize = 0;
const UNIVERSAL_LAYOUT_VERSION: u8 = 0x10;
const BITS_PER_BYTE: u32 = 8;

const DAILY_DATE_OFFSET: usize = 1;
const DAILY_START_TIME_OFFSET: usize = 5;
const DAILY_ITEM_INTERVAL_OFFSET: usize = 7;
const DAILY_TOTAL_STEPS_OFFSET: usize = 8;
const DAILY_TOTAL_REST_CALORIES_OFFSET: usize = 12;
const DAILY_TOTAL_DISTANCE_OFFSET: usize = 16;
const DAILY_TOTAL_ACTIVE_TIME_OFFSET: usize = 20;
const DAILY_ITEM_COUNT_OFFSET: usize = 24;
const DAILY_TOTAL_ACTIVITY_CALORIES_OFFSET: usize = 26;
const DAILY_HEAD_LENGTH: usize = 36;
const DAILY_ITEM_LENGTH: usize = 10;
const STEP_SLOT_MINUTES: u32 = 15;

const WORKOUT_START_OFFSET: usize = 5;
const HEART_RATE_INTERVAL_OFFSET: usize = 13;
const HEART_RATE_COUNT_OFFSET: usize = 15;
const SPORT_TYPE_OFFSET: usize = 23;
const TOTALS_OFFSET: usize = 24;
const DISTANCE_OFFSET: usize = 31;
const AVERAGE_HEART_RATE_OFFSET: usize = 38;
const MAXIMUM_HEART_RATE_OFFSET: usize = 39;
const ZONE_MINUTES_OFFSET: usize = 46;
const WORKOUT_ITEM_COUNT_OFFSET: usize = 74;
const WORKOUT_HEAD_LENGTH: usize = 76;
const HEART_RATE_ITEM_LENGTH: usize = 1;
const WORKOUT_ITEM_LENGTH: usize = 6;

const STEPS: BitField = BitField {
    first: 0,
    width: 18,
};
const DURATION: BitField = BitField {
    first: 18,
    width: 20,
};
const CALORIES: BitField = BitField {
    first: 38,
    width: 18,
};
const DISTANCE: BitField = BitField {
    first: 0,
    width: 18,
};
const WARM_UP: BitField = BitField {
    first: 0,
    width: 12,
};
const FAT_BURN: BitField = BitField {
    first: 12,
    width: 11,
};
const AEROBIC: BitField = BitField {
    first: 23,
    width: 11,
};
const ANAEROBIC: BitField = BitField {
    first: 34,
    width: 11,
};
const LIMIT: BitField = BitField {
    first: 45,
    width: 11,
};

/// One interval of the day; calories are kilocalories and distance is metres, as NoiseFit reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityInterval {
    pub steps: u16,
    pub raw_active_time: u8,
    pub activity_kilocalories: u16,
    pub distance_meters: u16,
    pub raw_rest_calories: u16,
}

/// The vendor states the unit of neither the start time nor the interval (it names the interval per_minute).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyActivity {
    pub date: LocalDate,
    pub raw_start_time: u16,
    pub raw_item_interval: u8,
    pub total_steps: u32,
    pub total_distance_meters: u32,
    pub raw_total_active_time: u32,
    pub total_activity_kilocalories: u32,
    pub raw_total_rest_calories: u32,
    pub intervals: Vec<ActivityInterval>,
}

impl DailyActivity {
    /// Item n of the day holds the steps of minutes 15n to 15n + 15, as NoiseFit reads it; `first_item` is the day
    /// index of this record's first item, which a resumed reply starts past 0.
    pub fn step_samples(
        &self,
        first_item: u16,
        offset: UtcOffset,
    ) -> Result<Vec<Sample>, InstantOutOfRange> {
        self.interval_samples(first_item, offset, |interval| {
            Measurement::StepCount(u32::from(interval.steps))
        })
    }

    /// Metres over each interval, laid out like the steps.
    pub fn distance_samples(
        &self,
        first_item: u16,
        offset: UtcOffset,
    ) -> Result<Vec<Sample>, InstantOutOfRange> {
        self.interval_samples(first_item, offset, |interval| Measurement::Distance {
            meters: u32::from(interval.distance_meters),
        })
    }

    /// Active kilocalories over each interval, laid out like the steps.
    pub fn energy_samples(
        &self,
        first_item: u16,
        offset: UtcOffset,
    ) -> Result<Vec<Sample>, InstantOutOfRange> {
        self.interval_samples(first_item, offset, |interval| Measurement::ActiveEnergy {
            joules: joules_from_kilocalories(u32::from(interval.activity_kilocalories)),
        })
    }

    fn interval_samples(
        &self,
        first_item: u16,
        offset: UtcOffset,
        measurement: impl Fn(&ActivityInterval) -> Measurement,
    ) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.date,
            offset,
        };
        (u32::from(first_item)..)
            .zip(&self.intervals)
            .map(|(slot, interval)| {
                Ok(Sample {
                    start: slot_start(day, slot)?,
                    end: slot_start(day, slot + 1)?,
                    measurement: measurement(interval),
                })
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneMinutes {
    pub warm_up: u16,
    pub fat_burn: u16,
    pub aerobic: u16,
    pub anaerobic: u16,
    pub limit: u16,
}

/// The vendor states the units of neither calories nor distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkoutInterval {
    pub steps: u16,
    pub raw_calories: u16,
    pub raw_distance: u16,
}

/// `sport_type` is the IDO sport code (48 outdoor run, 52 outdoor walk, ...); the vendor states the units of
/// neither duration, calories nor distance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workout {
    pub started_at: LocalDateTime,
    pub sport_type: u8,
    pub steps: u32,
    pub raw_duration: u32,
    pub raw_calories: u32,
    pub raw_distance: u32,
    pub average_bpm: u8,
    pub maximum_bpm: u8,
    pub zone_minutes: ZoneMinutes,
    pub heart_rate_interval_minutes: u16,
    pub heart_rates_bpm: Vec<u8>,
    pub intervals: Vec<WorkoutInterval>,
}

struct BitField {
    first: u32,
    width: u32,
}

impl BitField {
    fn read(&self, packed: u64) -> u32 {
        let mask = (1u64 << self.width) - 1;
        u32::try_from((packed >> self.first) & mask).expect("fields are at most 20 bits wide")
    }
}

/// Data type 8 in its base layout; version 0x10 and later use a 64-byte head that is mapped only by name.
pub fn decode_daily_activity(record: &[u8]) -> Result<DailyActivity, Error> {
    require_base_layout(record)?;
    let item_count = usize::from(u16_at(record, DAILY_ITEM_COUNT_OFFSET)?);
    let intervals =
        items_at::<DAILY_ITEM_LENGTH>(record, DAILY_HEAD_LENGTH, item_count * DAILY_ITEM_LENGTH)?
            .iter()
            .map(activity_interval)
            .collect();
    Ok(DailyActivity {
        date: date_at(record, DAILY_DATE_OFFSET)?,
        raw_start_time: u16_at(record, DAILY_START_TIME_OFFSET)?,
        raw_item_interval: byte_at(record, DAILY_ITEM_INTERVAL_OFFSET)?,
        total_steps: u32_at(record, DAILY_TOTAL_STEPS_OFFSET)?,
        total_distance_meters: u32_at(record, DAILY_TOTAL_DISTANCE_OFFSET)?,
        raw_total_active_time: u32_at(record, DAILY_TOTAL_ACTIVE_TIME_OFFSET)?,
        total_activity_kilocalories: u32_at(record, DAILY_TOTAL_ACTIVITY_CALORIES_OFFSET)?,
        raw_total_rest_calories: u32_at(record, DAILY_TOTAL_REST_CALORIES_OFFSET)?,
        intervals,
    })
}

/// The leading mode byte is not described, so it is not read.
fn activity_interval(
    &[
        _mode,
        steps_0,
        steps_1,
        active_time,
        activity_0,
        activity_1,
        distance_0,
        distance_1,
        rest_0,
        rest_1,
    ]: &[u8; DAILY_ITEM_LENGTH],
) -> ActivityInterval {
    ActivityInterval {
        steps: u16::from_le_bytes([steps_0, steps_1]),
        raw_active_time: active_time,
        activity_kilocalories: u16::from_le_bytes([activity_0, activity_1]),
        distance_meters: u16::from_le_bytes([distance_0, distance_1]),
        raw_rest_calories: u16::from_le_bytes([rest_0, rest_1]),
    }
}

/// Data type 4 in its base layout (version below 0x10); the speed and cadence lists after the intervals are not read.
pub fn decode_workout(record: &[u8]) -> Result<Workout, Error> {
    require_base_layout(record)?;
    let totals = packed_at::<8>(record, TOTALS_OFFSET)?;
    let heart_rate_count = usize::from(u16_at(record, HEART_RATE_COUNT_OFFSET)?);
    let heart_rates_bpm =
        items_at::<HEART_RATE_ITEM_LENGTH>(record, WORKOUT_HEAD_LENGTH, heart_rate_count)?
            .iter()
            .map(|&[bpm]| bpm)
            .collect();
    let item_count = usize::from(u16_at(record, WORKOUT_ITEM_COUNT_OFFSET)?);
    let intervals = items_at::<WORKOUT_ITEM_LENGTH>(
        record,
        WORKOUT_HEAD_LENGTH + heart_rate_count,
        item_count * WORKOUT_ITEM_LENGTH,
    )?
    .iter()
    .map(
        |&[
            steps_0,
            steps_1,
            calories_0,
            calories_1,
            distance_0,
            distance_1,
        ]| WorkoutInterval {
            steps: u16::from_le_bytes([steps_0, steps_1]),
            raw_calories: u16::from_le_bytes([calories_0, calories_1]),
            raw_distance: u16::from_le_bytes([distance_0, distance_1]),
        },
    )
    .collect();
    Ok(Workout {
        started_at: date_time_at(record, WORKOUT_START_OFFSET)?,
        sport_type: byte_at(record, SPORT_TYPE_OFFSET)?,
        steps: STEPS.read(totals),
        raw_duration: DURATION.read(totals),
        raw_calories: CALORIES.read(totals),
        raw_distance: DISTANCE.read(packed_at::<3>(record, DISTANCE_OFFSET)?),
        average_bpm: byte_at(record, AVERAGE_HEART_RATE_OFFSET)?,
        maximum_bpm: byte_at(record, MAXIMUM_HEART_RATE_OFFSET)?,
        zone_minutes: zone_minutes(packed_at::<7>(record, ZONE_MINUTES_OFFSET)?),
        heart_rate_interval_minutes: u16_at(record, HEART_RATE_INTERVAL_OFFSET)?,
        heart_rates_bpm,
        intervals,
    })
}

fn zone_minutes(packed: u64) -> ZoneMinutes {
    let minutes = |field: BitField| {
        u16::try_from(field.read(packed)).expect("zones are at most 12 bits wide")
    };
    ZoneMinutes {
        warm_up: minutes(WARM_UP),
        fat_burn: minutes(FAT_BURN),
        aerobic: minutes(AEROBIC),
        anaerobic: minutes(ANAEROBIC),
        limit: minutes(LIMIT),
    }
}

fn slot_start(day: LocalDay, slot: u32) -> Result<UnixSeconds, InstantOutOfRange> {
    day.instant(slot * STEP_SLOT_MINUTES)
        .ok_or(InstantOutOfRange)
}

fn require_base_layout(record: &[u8]) -> Result<(), Error> {
    match byte_at(record, VERSION_OFFSET)? {
        version if version >= UNIVERSAL_LAYOUT_VERSION => {
            Err(Error::UnsupportedRecordVersion { version })
        }
        _ => Ok(()),
    }
}

/// `LENGTH` little-endian bytes as one integer, for fields packed across byte boundaries.
fn packed_at<const LENGTH: usize>(record: &[u8], offset: usize) -> Result<u64, Error> {
    let bytes = array_at::<LENGTH>(record, offset)?;
    Ok(bytes.iter().rev().fold(0, |packed, &byte| {
        (packed << BITS_PER_BYTE) | u64::from(byte)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAILY_HEAD: [u8; 36] = [
        0x01, 0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x0F, 0xE5, 0x20, 0x00, 0x00, 0x72, 0x06, 0x00,
        0x00, 0xE8, 0x17, 0x00, 0x00, 0x5F, 0x00, 0x00, 0x00, 0x02, 0x00, 0x36, 0x01, 0x00, 0x00,
        0x1E, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    const DAILY_ITEMS: [u8; 20] = [
        0x01, 0xA4, 0x01, 0x0C, 0x12, 0x00, 0x2C, 0x01, 0x09, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x09, 0x00,
    ];
    const WORKOUT_HEAD: [u8; 76] = [
        0x01, 0xEE, 0xEE, 0xEE, 0xEE, 0xEA, 0x07, 0x0B, 0x1D, 0x06, 0x2D, 0x0A, 0x00, 0x01, 0x00,
        0x03, 0x00, 0x01, 0x00, 0xEE, 0xEE, 0xEE, 0x00, 0x30, 0x88, 0x13, 0x20, 0x1C, 0x80, 0x3E,
        0x00, 0x80, 0x0C, 0xFC, 0xEE, 0xEE, 0xEE, 0x01, 0x8E, 0xAB, 0x00, 0x00, 0xEE, 0xEE, 0xEE,
        0xEE, 0x0A, 0x40, 0x01, 0x0F, 0x14, 0x40, 0x00, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE,
        0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0x00, 0x00, 0x00, 0x00, 0x02,
        0x00,
    ];
    const WORKOUT_TAIL: [u8; 19] = [
        0x78, 0x87, 0x96, 0x3C, 0x00, 0x05, 0x00, 0x2D, 0x00, 0x46, 0x00, 0x06, 0x00, 0x34, 0x00,
        0xAB, 0xAB, 0xAB, 0xAB,
    ];

    fn workout() -> Workout {
        decode_workout(&[&WORKOUT_HEAD[..], &WORKOUT_TAIL].concat()).expect("the fixture is whole")
    }

    #[test]
    fn decodes_a_daily_activity_record() {
        let record = [&DAILY_HEAD[..], &DAILY_ITEMS].concat();

        assert_eq!(
            decode_daily_activity(&record),
            Ok(DailyActivity {
                date: LocalDate {
                    year: 2026,
                    month: 11,
                    day: 29
                },
                raw_start_time: 0,
                raw_item_interval: 15,
                total_steps: 8421,
                total_distance_meters: 6120,
                raw_total_active_time: 95,
                total_activity_kilocalories: 310,
                raw_total_rest_calories: 1650,
                intervals: vec![
                    ActivityInterval {
                        steps: 420,
                        raw_active_time: 12,
                        activity_kilocalories: 18,
                        distance_meters: 300,
                        raw_rest_calories: 9,
                    },
                    ActivityInterval {
                        steps: 0,
                        raw_active_time: 0,
                        activity_kilocalories: 0,
                        distance_meters: 0,
                        raw_rest_calories: 9,
                    },
                ],
            })
        );
    }

    #[test]
    fn rejects_the_universal_daily_layout() {
        let mut record = [&DAILY_HEAD[..], &DAILY_ITEMS].concat();
        record[VERSION_OFFSET] = 0x10;

        assert_eq!(
            decode_daily_activity(&record),
            Err(Error::UnsupportedRecordVersion { version: 0x10 })
        );
    }

    #[test]
    fn decodes_the_start_sport_and_heart_rate_summary_of_a_workout() {
        let workout = workout();

        assert_eq!(
            (
                workout.started_at,
                workout.sport_type,
                workout.average_bpm,
                workout.maximum_bpm,
                workout.heart_rate_interval_minutes
            ),
            (
                LocalDateTime {
                    year: 2026,
                    month: 11,
                    day: 29,
                    hour: 6,
                    minute: 45,
                    second: 10
                },
                48,
                142,
                171,
                1
            )
        );
    }

    #[test]
    fn unpacks_steps_duration_and_calories_from_one_u64() {
        let workout = workout();

        assert_eq!(
            (workout.steps, workout.raw_duration, workout.raw_calories),
            (5000, 1800, 250)
        );
    }

    #[test]
    fn joins_the_distance_from_the_top_byte_and_ten_masked_bits() {
        assert_eq!(workout().raw_distance, 3200);
    }

    #[test]
    fn unpacks_the_five_zone_minutes() {
        assert_eq!(
            workout().zone_minutes,
            ZoneMinutes {
                warm_up: 10,
                fat_burn: 20,
                aerobic: 30,
                anaerobic: 5,
                limit: 2,
            }
        );
    }

    #[test]
    fn reads_heart_rates_then_intervals_after_the_head() {
        let workout = workout();

        assert_eq!(
            (workout.heart_rates_bpm, workout.intervals),
            (
                vec![120, 135, 150],
                vec![
                    WorkoutInterval {
                        steps: 60,
                        raw_calories: 5,
                        raw_distance: 45
                    },
                    WorkoutInterval {
                        steps: 70,
                        raw_calories: 6,
                        raw_distance: 52
                    },
                ]
            )
        );
    }

    #[test]
    fn rejects_the_universal_workout_layouts() {
        let mut record = [&WORKOUT_HEAD[..], &WORKOUT_TAIL].concat();
        record[VERSION_OFFSET] = 0x30;

        assert_eq!(
            decode_workout(&record),
            Err(Error::UnsupportedRecordVersion { version: 0x30 })
        );
    }

    #[test]
    fn lays_resumed_step_items_in_15_minute_slots_from_their_day_index() {
        let record = [&DAILY_HEAD[..], &DAILY_ITEMS].concat();
        let steps = |start, end, count| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::StepCount(count),
        };

        assert_eq!(
            decode_daily_activity(&record)
                .ok()
                .map(|day| day.step_samples(36, UtcOffset { minutes: 330 })),
            Some(Ok(vec![
                steps(1_795_923_000, 1_795_923_900, 420),
                steps(1_795_923_900, 1_795_924_800, 0),
            ]))
        );
    }

    #[test]
    fn lays_the_metres_of_each_interval_in_its_15_minute_slot() {
        let record = [&DAILY_HEAD[..], &DAILY_ITEMS].concat();
        let metres = |start, end, meters| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Distance { meters },
        };

        assert_eq!(
            decode_daily_activity(&record)
                .ok()
                .map(|day| day.distance_samples(36, UtcOffset { minutes: 330 })),
            Some(Ok(vec![
                metres(1_795_923_000, 1_795_923_900, 300),
                metres(1_795_923_900, 1_795_924_800, 0),
            ]))
        );
    }

    #[test]
    fn turns_the_kilocalories_of_each_interval_into_joules() {
        let record = [&DAILY_HEAD[..], &DAILY_ITEMS].concat();

        assert_eq!(
            decode_daily_activity(&record)
                .ok()
                .and_then(|day| day.energy_samples(36, UtcOffset { minutes: 330 }).ok())
                .map(|samples| samples[0].measurement),
            Some(Measurement::ActiveEnergy { joules: 75_312 })
        );
    }
}
