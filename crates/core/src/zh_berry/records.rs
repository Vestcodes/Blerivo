use super::Error;
use super::history::{FitnessKind, FitnessRecordId, RECORD_KEY_LENGTH};
use crate::readings::SleepStage;
use crate::time::{LocalDateTime, UnixSeconds};
use crate::zh_common::{SleepSession, SleepSpan};

const PARSED_STRUCT_VERSION: u8 = 1;
const HOURS_PER_DAY: usize = 24;
const HEART_RATE_SLOTS: usize = 288;
const DAY_SLOTS: usize = 144;
const MONTH_OFFSET: usize = 2;
const DAY_OFFSET: usize = 3;
const HOUR_OFFSET: usize = 4;
const MINUTE_OFFSET: usize = 5;
const SECOND_OFFSET: usize = 6;
const KIND_OFFSET: usize = 7;
const STRUCT_VERSION_OFFSET: usize = 8;
const DATA_OFFSET: usize = RECORD_KEY_LENGTH;

const DAILY_LENGTH: usize = 284;
const DISTANCE_SUM_OFFSET: usize = 13;
const CALORIE_SUM_OFFSET: usize = 17;
const HOURLY_STEPS_OFFSET: usize = 21;
const HOURLY_DISTANCE_OFFSET: usize = 69;
const HOURLY_CALORIES_OFFSET: usize = 117;
const STEPS_FREQUENCY_OFFSET: usize = 165;
const DISTANCE_FREQUENCY_OFFSET: usize = 166;
const CALORIE_FREQUENCY_OFFSET: usize = 167;
const HBA_OFFSET: usize = 168;
const TODAY_STEPS_OFFSET: usize = 170;
const TODAY_CALORIES_OFFSET: usize = 174;
const TODAY_SLEEP_OFFSET: usize = 178;
const TODAY_WALK_CALORIES_OFFSET: usize = 180;
const TODAY_SPORT_CALORIES_OFFSET: usize = 184;
const HOURLY_WALK_CALORIES_OFFSET: usize = 188;
const HOURLY_SPORT_CALORIES_OFFSET: usize = 236;

const SLEEP_LENGTH: usize = 885;
const SLEEP_END_OFFSET: usize = 13;
const SLEEP_DURATION_OFFSET: usize = 17;
const SLEEP_SCORE_OFFSET: usize = 19;
const AWAKE_TIME_OFFSET: usize = 20;
const AWAKE_PERCENT_OFFSET: usize = 22;
const LIGHT_TIME_OFFSET: usize = 23;
const LIGHT_PERCENT_OFFSET: usize = 25;
const DEEP_TIME_OFFSET: usize = 27;
const DEEP_PERCENT_OFFSET: usize = 29;
const REM_TIME_OFFSET: usize = 31;
const REM_PERCENT_OFFSET: usize = 33;
const SEGMENT_COUNT_OFFSET: usize = 35;
const SEGMENTS_OFFSET: usize = 36;
const SEGMENT_LENGTH: usize = 7;
const SEGMENT_DURATION_OFFSET: usize = 4;
const SEGMENT_STAGE_OFFSET: usize = 6;
const MAX_SLEEP_SEGMENTS: usize = 120;
const SLEEP_TYPE_OFFSET: usize = 876;
const READINESS_SCORE_OFFSET: usize = 877;
const BREATH_RATE_OFFSET: usize = 881;
const DAYTIME_SLEEP: u8 = 0;
const NIGHT_SLEEP: u8 = 1;

const HEART_RATE_LENGTH: usize = 350;
const HEART_RATE_MAX_OFFSET: usize = 297;
const HEART_RATE_MIN_OFFSET: usize = 298;
const HEART_RATE_FREQUENCY_OFFSET: usize = 299;
const RESTING_HEART_RATE_OFFSET: usize = 301;
const HEART_RATE_HOURLY_MAX_OFFSET: usize = 302;
const HEART_RATE_HOURLY_MIN_OFFSET: usize = 326;

const SPO2_LENGTH: usize = 204;
const SPO2_HOURLY_MAX_OFFSET: usize = 153;
const SPO2_HOURLY_MIN_OFFSET: usize = 177;
const SPO2_MAX_OFFSET: usize = 201;
const SPO2_MIN_OFFSET: usize = 202;
const SPO2_FREQUENCY_OFFSET: usize = 203;

const SPOT_SPO2_LENGTH: usize = 15;
const SPOT_SPO2_VALUE_OFFSET: usize = 13;

const STRESS_LENGTH: usize = 156;
const STRESS_MAX_OFFSET: usize = 153;
const STRESS_MIN_OFFSET: usize = 154;
const STRESS_FREQUENCY_OFFSET: usize = 155;

const STANDING_LENGTH: usize = 34;
const HOURLY_FREQUENCY_OFFSET: usize = 33;

const ACTIVITY_DURATION_LENGTH: usize = 76;
const DAILY_SHARE_OFFSET: usize = 34;
const CATEGORY_SHARES_OFFSET: usize = 37;
const SHARE_LENGTH: usize = 3;
const SHARE_PERCENT_OFFSET: usize = 2;
const SPORT_CATEGORIES: usize = 13;

const WATER_ENTRIES_OFFSET: usize = 13;
const WATER_ENTRY_LENGTH: usize = 6;
const WATER_AMOUNT_OFFSET: usize = 4;
const MIN_PARSED_WATER_LENGTH: u32 = 6;

#[derive(Debug, Clone, PartialEq)]
pub enum FitnessRecord {
    Daily(DailyActivity),
    Sleep(SleepRecord),
    ContinuousHeartRate(HeartRateDay),
    ContinuousSpo2(Spo2Day),
    SpotSpo2(SpotSpo2),
    ContinuousStress(StressDay),
    EffectiveStanding(StandingDay),
    ActivityDuration(ActivityDurationDay),
    DrinkWater(Vec<WaterIntake>),
}

type RecordDecoder = fn(&[u8]) -> Result<FitnessRecord, Error>;

/// The kinds the vendor's native parser handles; it has no layout for the others.
const RECORD_DECODERS: [(FitnessKind, RecordDecoder); 9] = [
    (FitnessKind::DAILY, |record| {
        daily_activity(record).map(FitnessRecord::Daily)
    }),
    (FitnessKind::SLEEP, |record| {
        sleep_record(record).map(FitnessRecord::Sleep)
    }),
    (FitnessKind::CONTINUOUS_HEART_RATE, |record| {
        heart_rate_day(record).map(FitnessRecord::ContinuousHeartRate)
    }),
    (FitnessKind::CONTINUOUS_SPO2, |record| {
        spo2_day(record).map(FitnessRecord::ContinuousSpo2)
    }),
    (FitnessKind::SPOT_SPO2, |record| {
        spot_spo2(record).map(FitnessRecord::SpotSpo2)
    }),
    (FitnessKind::CONTINUOUS_STRESS, |record| {
        stress_day(record).map(FitnessRecord::ContinuousStress)
    }),
    (FitnessKind::EFFECTIVE_STANDING, |record| {
        standing_day(record).map(FitnessRecord::EffectiveStanding)
    }),
    (FitnessKind::ACTIVITY_DURATION, |record| {
        activity_duration_day(record).map(FitnessRecord::ActivityDuration)
    }),
    (FitnessKind::DRINK_WATER, |record| {
        water_intakes(record).map(FitnessRecord::DrinkWater)
    }),
];

/// Day totals and hourly series; the hourly distance is metres and the hourly calories are kcal, while the facts
/// give no unit for the day sums or sleep, nor a meaning for the frequencies and HBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyActivity {
    pub recorded_at: LocalDateTime,
    pub step_sum: u32,
    pub distance_sum: u32,
    pub calorie_sum: u32,
    pub hourly_steps: [u16; HOURS_PER_DAY],
    pub hourly_distance: [u16; HOURS_PER_DAY],
    pub hourly_calories: [u16; HOURS_PER_DAY],
    pub steps_frequency: u8,
    pub distance_frequency: u8,
    pub calorie_frequency: u8,
    pub hba: u16,
    pub today_steps: u32,
    pub today_calories: u32,
    pub today_sleep: u16,
    pub today_walk_calories: u32,
    pub today_sport_calories: u32,
    pub hourly_walk_calories: [u16; HOURS_PER_DAY],
    pub hourly_sport_calories: [u16; HOURS_PER_DAY],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepType {
    Daytime,
    Night,
    Other(u8),
}

impl From<u8> for SleepType {
    fn from(code: u8) -> Self {
        match code {
            DAYTIME_SLEEP => SleepType::Daytime,
            NIGHT_SLEEP => SleepType::Night,
            other => SleepType::Other(other),
        }
    }
}

/// Time in one stage, in the record's unstated duration unit, and its share in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StageTotal {
    pub time: u16,
    pub percent: u16,
}

/// One sleep session; the facts give no unit for durations nor a scale for readiness, and breath is per minute by name only.
#[derive(Debug, Clone, PartialEq)]
pub struct SleepRecord {
    pub session: SleepSession,
    pub duration: u16,
    pub score: u8,
    pub awake: StageTotal,
    pub light: StageTotal,
    pub deep: StageTotal,
    pub rem: StageTotal,
    pub sleep_type: SleepType,
    pub readiness_score: f32,
    pub average_breath_rate: f32,
}

/// 288 slots of `frequency` minutes from local midnight of the record date; 0 and 255 mean no reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateDay {
    pub recorded_at: LocalDateTime,
    pub bpm: [u8; HEART_RATE_SLOTS],
    pub max_bpm: u8,
    pub min_bpm: u8,
    pub frequency: u16,
    pub resting_bpm: u8,
    pub hourly_max_bpm: [u8; HOURS_PER_DAY],
    pub hourly_min_bpm: [u8; HOURS_PER_DAY],
}

/// 144 slots of `frequency` minutes from local midnight of the record date; 0 means no reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spo2Day {
    pub recorded_at: LocalDateTime,
    pub percent: [u8; DAY_SLOTS],
    pub hourly_max_percent: [u8; HOURS_PER_DAY],
    pub hourly_min_percent: [u8; HOURS_PER_DAY],
    pub max_percent: u8,
    pub min_percent: u8,
    pub frequency: u8,
}

/// A manual SpO2 measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotSpo2 {
    pub at: UnixSeconds,
    pub percent: u16,
}

/// 144 slots of `frequency` minutes from local midnight of the record date, scored 0 to 100; 0 means no reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StressDay {
    pub recorded_at: LocalDateTime,
    pub values: [u8; DAY_SLOTS],
    pub max: u8,
    pub min: u8,
    pub frequency: u8,
}

/// Standing per hour, in an unstated unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandingDay {
    pub recorded_at: LocalDateTime,
    pub hourly: [u8; HOURS_PER_DAY],
    pub frequency: u8,
}

/// Active time in an unstated unit, and its share in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityShare {
    pub time: u16,
    pub percent: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryShares {
    pub running: ActivityShare,
    pub walking: ActivityShare,
    pub cycling: ActivityShare,
    pub swimming: ActivityShare,
    pub fitness_exercise: ActivityShare,
    pub outdoor: ActivityShare,
    pub ball_game: ActivityShare,
    pub yoga: ActivityShare,
    pub winter: ActivityShare,
    pub dance_movement: ActivityShare,
    pub aquatic: ActivityShare,
    pub leisure: ActivityShare,
    pub other: ActivityShare,
}

/// Active time per hour, for the day and per sport category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityDurationDay {
    pub recorded_at: LocalDateTime,
    pub hourly: [u8; HOURS_PER_DAY],
    pub frequency: u8,
    pub day: ActivityShare,
    pub categories: CategoryShares,
}

/// One drink; the facts state no unit for `amount`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaterIntake {
    pub at: UnixSeconds,
    pub amount: i16,
}

/// The listed record in the joined daily file, found by its key as the vendor does;
/// `None` when the key is absent or the file ends inside the record.
pub fn find_fitness_record<'a>(file: &'a [u8], id: &FitnessRecordId) -> Option<&'a [u8]> {
    let key = id.key();
    let start = file
        .windows(RECORD_KEY_LENGTH)
        .position(|window| window == key)?;
    file.get(start..start.checked_add(id.length as usize)?)
}

/// The key's kind and struct version pick the layout; the vendor parses version 1 only.
pub fn decode_fitness_record(record: &[u8]) -> Result<FitnessRecord, Error> {
    require_length(record, "record key", RECORD_KEY_LENGTH)?;
    let kind = FitnessKind(record[KIND_OFFSET]);
    let version = record[STRUCT_VERSION_OFFSET];
    let unsupported = Error::UnsupportedRecord {
        kind: kind.0,
        version,
    };
    if version != PARSED_STRUCT_VERSION {
        return Err(unsupported);
    }
    let (_, decode) = RECORD_DECODERS
        .iter()
        .find(|(decoded_kind, _)| *decoded_kind == kind)
        .ok_or(unsupported)?;
    decode(record)
}

fn daily_activity(record: &[u8]) -> Result<DailyActivity, Error> {
    require_length(record, "daily record", DAILY_LENGTH)?;
    Ok(DailyActivity {
        recorded_at: recorded_at(record),
        step_sum: u32_at(record, DATA_OFFSET),
        distance_sum: u32_at(record, DISTANCE_SUM_OFFSET),
        calorie_sum: u32_at(record, CALORIE_SUM_OFFSET),
        hourly_steps: u16_series(record, HOURLY_STEPS_OFFSET),
        hourly_distance: u16_series(record, HOURLY_DISTANCE_OFFSET),
        hourly_calories: u16_series(record, HOURLY_CALORIES_OFFSET),
        steps_frequency: record[STEPS_FREQUENCY_OFFSET],
        distance_frequency: record[DISTANCE_FREQUENCY_OFFSET],
        calorie_frequency: record[CALORIE_FREQUENCY_OFFSET],
        hba: u16_at(record, HBA_OFFSET),
        today_steps: u32_at(record, TODAY_STEPS_OFFSET),
        today_calories: u32_at(record, TODAY_CALORIES_OFFSET),
        today_sleep: u16_at(record, TODAY_SLEEP_OFFSET),
        today_walk_calories: u32_at(record, TODAY_WALK_CALORIES_OFFSET),
        today_sport_calories: u32_at(record, TODAY_SPORT_CALORIES_OFFSET),
        hourly_walk_calories: u16_series(record, HOURLY_WALK_CALORIES_OFFSET),
        hourly_sport_calories: u16_series(record, HOURLY_SPORT_CALORIES_OFFSET),
    })
}

fn sleep_record(record: &[u8]) -> Result<SleepRecord, Error> {
    require_length(record, "sleep record", SLEEP_LENGTH)?;
    Ok(SleepRecord {
        session: SleepSession {
            starts_at: UnixSeconds(u32_at(record, DATA_OFFSET)),
            ends_at: UnixSeconds(u32_at(record, SLEEP_END_OFFSET)),
            stages: sleep_spans(record)?,
        },
        duration: u16_at(record, SLEEP_DURATION_OFFSET),
        score: record[SLEEP_SCORE_OFFSET],
        awake: StageTotal {
            time: u16_at(record, AWAKE_TIME_OFFSET),
            percent: u16::from(record[AWAKE_PERCENT_OFFSET]),
        },
        light: stage_total(record, LIGHT_TIME_OFFSET, LIGHT_PERCENT_OFFSET),
        deep: stage_total(record, DEEP_TIME_OFFSET, DEEP_PERCENT_OFFSET),
        rem: stage_total(record, REM_TIME_OFFSET, REM_PERCENT_OFFSET),
        sleep_type: SleepType::from(record[SLEEP_TYPE_OFFSET]),
        readiness_score: f32_at(record, READINESS_SCORE_OFFSET),
        average_breath_rate: f32_at(record, BREATH_RATE_OFFSET),
    })
}

/// Seven-byte segments: start (u32 LE), duration (u16 LE) and stage; the record has room for 120.
fn sleep_spans(record: &[u8]) -> Result<Vec<SleepSpan>, Error> {
    let count = usize::from(record[SEGMENT_COUNT_OFFSET]);
    if count > MAX_SLEEP_SEGMENTS {
        return Err(Error::ValueOutOfRange {
            field: "sleep_distribution_data_list_count",
            value: count as u64,
        });
    }
    let segments = &record[SEGMENTS_OFFSET..SEGMENTS_OFFSET + count * SEGMENT_LENGTH];
    let (segments, _) = segments.as_chunks::<SEGMENT_LENGTH>();
    Ok(segments
        .iter()
        .map(|segment| SleepSpan {
            starts_at: UnixSeconds(u32_at(segment, 0)),
            duration: u32::from(u16_at(segment, SEGMENT_DURATION_OFFSET)),
            stage: SleepStage::from(segment[SEGMENT_STAGE_OFFSET]),
        })
        .collect())
}

fn stage_total(record: &[u8], time_offset: usize, percent_offset: usize) -> StageTotal {
    StageTotal {
        time: u16_at(record, time_offset),
        percent: u16_at(record, percent_offset),
    }
}

fn heart_rate_day(record: &[u8]) -> Result<HeartRateDay, Error> {
    require_length(record, "heart rate record", HEART_RATE_LENGTH)?;
    Ok(HeartRateDay {
        recorded_at: recorded_at(record),
        bpm: u8_series(record, DATA_OFFSET),
        max_bpm: record[HEART_RATE_MAX_OFFSET],
        min_bpm: record[HEART_RATE_MIN_OFFSET],
        frequency: slot_minutes(
            u16_at(record, HEART_RATE_FREQUENCY_OFFSET),
            "continuous_heart_rate_frequency",
        )?,
        resting_bpm: record[RESTING_HEART_RATE_OFFSET],
        hourly_max_bpm: u8_series(record, HEART_RATE_HOURLY_MAX_OFFSET),
        hourly_min_bpm: u8_series(record, HEART_RATE_HOURLY_MIN_OFFSET),
    })
}

fn spo2_day(record: &[u8]) -> Result<Spo2Day, Error> {
    require_length(record, "SpO2 record", SPO2_LENGTH)?;
    Ok(Spo2Day {
        recorded_at: recorded_at(record),
        percent: u8_series(record, DATA_OFFSET),
        hourly_max_percent: u8_series(record, SPO2_HOURLY_MAX_OFFSET),
        hourly_min_percent: u8_series(record, SPO2_HOURLY_MIN_OFFSET),
        max_percent: record[SPO2_MAX_OFFSET],
        min_percent: record[SPO2_MIN_OFFSET],
        frequency: slot_minutes(record[SPO2_FREQUENCY_OFFSET], "continuous_spo2_frequency")?,
    })
}

fn spot_spo2(record: &[u8]) -> Result<SpotSpo2, Error> {
    require_length(record, "spot SpO2 record", SPOT_SPO2_LENGTH)?;
    Ok(SpotSpo2 {
        at: UnixSeconds(u32_at(record, DATA_OFFSET)),
        percent: u16_at(record, SPOT_SPO2_VALUE_OFFSET),
    })
}

fn stress_day(record: &[u8]) -> Result<StressDay, Error> {
    require_length(record, "stress record", STRESS_LENGTH)?;
    Ok(StressDay {
        recorded_at: recorded_at(record),
        values: u8_series(record, DATA_OFFSET),
        max: record[STRESS_MAX_OFFSET],
        min: record[STRESS_MIN_OFFSET],
        frequency: slot_minutes(record[STRESS_FREQUENCY_OFFSET], "stress_frequency")?,
    })
}

/// A slot of no length would stack every reading at midnight.
fn slot_minutes<T: Copy + Into<u64>>(minutes: T, field: &'static str) -> Result<T, Error> {
    match minutes.into() {
        0 => Err(Error::ValueOutOfRange { field, value: 0 }),
        _ => Ok(minutes),
    }
}

fn standing_day(record: &[u8]) -> Result<StandingDay, Error> {
    require_length(record, "standing record", STANDING_LENGTH)?;
    Ok(StandingDay {
        recorded_at: recorded_at(record),
        hourly: u8_series(record, DATA_OFFSET),
        frequency: record[HOURLY_FREQUENCY_OFFSET],
    })
}

fn activity_duration_day(record: &[u8]) -> Result<ActivityDurationDay, Error> {
    require_length(record, "activity duration record", ACTIVITY_DURATION_LENGTH)?;
    let [
        running,
        walking,
        cycling,
        swimming,
        fitness_exercise,
        outdoor,
        ball_game,
        yoga,
        winter,
        dance_movement,
        aquatic,
        leisure,
        other,
    ]: [ActivityShare; SPORT_CATEGORIES] = std::array::from_fn(|category| {
        activity_share(record, CATEGORY_SHARES_OFFSET + category * SHARE_LENGTH)
    });
    Ok(ActivityDurationDay {
        recorded_at: recorded_at(record),
        hourly: u8_series(record, DATA_OFFSET),
        frequency: record[HOURLY_FREQUENCY_OFFSET],
        day: activity_share(record, DAILY_SHARE_OFFSET),
        categories: CategoryShares {
            running,
            walking,
            cycling,
            swimming,
            fitness_exercise,
            outdoor,
            ball_game,
            yoga,
            winter,
            dance_movement,
            aquatic,
            leisure,
            other,
        },
    })
}

fn activity_share(record: &[u8], offset: usize) -> ActivityShare {
    ActivityShare {
        time: u16_at(record, offset),
        percent: record[offset + SHARE_PERCENT_OFFSET],
    }
}

/// As the vendor does, entries are read only when their byte count is a non-zero multiple of 6.
fn water_intakes(record: &[u8]) -> Result<Vec<WaterIntake>, Error> {
    require_length(record, "drink-water record", WATER_ENTRIES_OFFSET)?;
    let entries_length = u32_at(record, DATA_OFFSET);
    if entries_length < MIN_PARSED_WATER_LENGTH
        || !entries_length.is_multiple_of(WATER_ENTRY_LENGTH as u32)
    {
        return Ok(Vec::new());
    }
    let end = WATER_ENTRIES_OFFSET.saturating_add(entries_length as usize);
    require_length(record, "drink-water record", end)?;
    let (entries, _) = record[WATER_ENTRIES_OFFSET..end].as_chunks::<WATER_ENTRY_LENGTH>();
    Ok(entries
        .iter()
        .map(|entry| WaterIntake {
            at: UnixSeconds(u32_at(entry, 0)),
            amount: i16::from_le_bytes([
                entry[WATER_AMOUNT_OFFSET],
                entry[WATER_AMOUNT_OFFSET + 1],
            ]),
        })
        .collect())
}

fn recorded_at(record: &[u8]) -> LocalDateTime {
    LocalDateTime {
        year: u16_at(record, 0),
        month: record[MONTH_OFFSET],
        day: record[DAY_OFFSET],
        hour: record[HOUR_OFFSET],
        minute: record[MINUTE_OFFSET],
        second: record[SECOND_OFFSET],
    }
}

fn require_length(record: &[u8], what: &'static str, minimum: usize) -> Result<(), Error> {
    if record.len() < minimum {
        return Err(Error::TooShort {
            what,
            length: record.len(),
            minimum,
        });
    }
    Ok(())
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(*le_word(bytes, offset))
}

fn f32_at(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(*le_word(bytes, offset))
}

fn le_word(bytes: &[u8], offset: usize) -> &[u8; 4] {
    bytes[offset..]
        .first_chunk()
        .expect("the record length was checked")
}

fn u8_series<const N: usize>(bytes: &[u8], offset: usize) -> [u8; N] {
    *bytes[offset..]
        .first_chunk()
        .expect("the record length was checked")
}

fn u16_series<const N: usize>(bytes: &[u8], offset: usize) -> [u16; N] {
    std::array::from_fn(|index| u16_at(bytes, offset + index * 2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zh_berry::decode_fitness_id_list;

    const NOVEMBER_29_2026: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 0,
        minute: 0,
        second: 0,
    };

    fn record(kind: u8, length: usize, fields: &[(usize, &[u8])]) -> Vec<u8> {
        let mut record = vec![0; length];
        record[..9].copy_from_slice(&[0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x00, kind, 0x01]);
        for (offset, bytes) in fields {
            record[*offset..*offset + bytes.len()].copy_from_slice(bytes);
        }
        record
    }

    fn ends<T: Copy + Default, const N: usize>(first: T, last: T) -> [T; N] {
        let mut series = [T::default(); N];
        series[0] = first;
        series[N - 1] = last;
        series
    }

    fn daily_record_id() -> FitnessRecordId {
        let reply = [
            0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72, 0x1D, 0xDA, 0x03, 0x1A, 0x0A, 0x18, 0x0A, 0x16,
            0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30,
            0x00, 0x10, 0x00, 0x18, 0x9C, 0x02, 0x20, 0x01,
        ];
        decode_fitness_id_list(&reply).unwrap().remove(0)
    }

    #[test]
    fn finds_a_listed_record_by_its_key_and_length() {
        let daily = record(0, 284, &[]);
        let mut file = vec![0xFF; 3];
        file.extend_from_slice(&daily);
        file.extend_from_slice(&[0xFF; 3]);

        assert_eq!(
            find_fitness_record(&file, &daily_record_id()),
            Some(&daily[..])
        );
    }

    #[test]
    fn finds_nothing_when_the_key_is_absent() {
        assert_eq!(
            find_fitness_record(&record(1, 284, &[]), &daily_record_id()),
            None
        );
    }

    #[test]
    fn finds_nothing_when_the_file_ends_inside_the_record() {
        assert_eq!(
            find_fitness_record(&record(0, 283, &[]), &daily_record_id()),
            None
        );
    }

    #[test]
    fn decodes_every_field_of_a_daily_record() {
        let daily = record(
            0,
            284,
            &[
                (9, &[0x10, 0x27, 0x00, 0x00]),
                (13, &[0x4C, 0x1D, 0x00, 0x00]),
                (17, &[0xA4, 0x01, 0x00, 0x00]),
                (21, &[0x64, 0x00]),
                (67, &[0x02, 0x01]),
                (69, &[0x50, 0x00]),
                (115, &[0x07, 0x00]),
                (117, &[0x05, 0x00]),
                (163, &[0x06, 0x00]),
                (165, &[0x0F]),
                (166, &[0x10]),
                (167, &[0x11]),
                (168, &[0x04, 0x03]),
                (170, &[0x28, 0x23, 0x00, 0x00]),
                (174, &[0x90, 0x01, 0x00, 0x00]),
                (178, &[0xE0, 0x01]),
                (180, &[0x2C, 0x01, 0x00, 0x00]),
                (184, &[0x64, 0x00, 0x00, 0x00]),
                (188, &[0x0B, 0x00]),
                (234, &[0x0C, 0x00]),
                (236, &[0x0D, 0x00]),
                (282, &[0x0E, 0x00]),
            ],
        );

        assert_eq!(
            decode_fitness_record(&daily),
            Ok(FitnessRecord::Daily(DailyActivity {
                recorded_at: NOVEMBER_29_2026,
                step_sum: 10_000,
                distance_sum: 7_500,
                calorie_sum: 420,
                hourly_steps: ends(100, 258),
                hourly_distance: ends(80, 7),
                hourly_calories: ends(5, 6),
                steps_frequency: 15,
                distance_frequency: 16,
                calorie_frequency: 17,
                hba: 772,
                today_steps: 9_000,
                today_calories: 400,
                today_sleep: 480,
                today_walk_calories: 300,
                today_sport_calories: 100,
                hourly_walk_calories: ends(11, 12),
                hourly_sport_calories: ends(13, 14),
            }))
        );
    }

    #[test]
    fn decodes_a_sleep_record_with_its_stage_segments() {
        let sleep = record(
            1,
            885,
            &[
                (9, &[0x60, 0x42, 0x0B, 0x6B]),
                (13, &[0xF0, 0xA7, 0x0B, 0x6B]),
                (17, &[0xAE, 0x01]),
                (19, &[0x55]),
                (20, &[0x14, 0x00]),
                (22, &[0x04]),
                (23, &[0xC8, 0x00]),
                (25, &[0x2E, 0x00]),
                (27, &[0x96, 0x00]),
                (29, &[0x23, 0x00]),
                (31, &[0x3C, 0x00]),
                (33, &[0x0E, 0x00]),
                (35, &[0x02]),
                (36, &[0x60, 0x42, 0x0B, 0x6B, 0x3C, 0x00, 0x01]),
                (43, &[0x70, 0x50, 0x0B, 0x6B, 0x1E, 0x00, 0x02]),
                (876, &[0x01]),
                (877, &[0x00, 0x00, 0x91, 0x42]),
                (881, &[0x00, 0x00, 0x64, 0x41]),
            ],
        );

        assert_eq!(
            decode_fitness_record(&sleep),
            Ok(FitnessRecord::Sleep(SleepRecord {
                session: SleepSession {
                    starts_at: UnixSeconds(1_795_900_000),
                    ends_at: UnixSeconds(1_795_926_000),
                    stages: vec![
                        SleepSpan {
                            starts_at: UnixSeconds(1_795_900_000),
                            duration: 60,
                            stage: SleepStage::Light,
                        },
                        SleepSpan {
                            starts_at: UnixSeconds(1_795_903_600),
                            duration: 30,
                            stage: SleepStage::Deep,
                        },
                    ],
                },
                duration: 430,
                score: 85,
                awake: StageTotal {
                    time: 20,
                    percent: 4
                },
                light: StageTotal {
                    time: 200,
                    percent: 46
                },
                deep: StageTotal {
                    time: 150,
                    percent: 35
                },
                rem: StageTotal {
                    time: 60,
                    percent: 14
                },
                sleep_type: SleepType::Night,
                readiness_score: 72.5,
                average_breath_rate: 14.25,
            }))
        );
    }

    #[test]
    fn rejects_more_sleep_segments_than_the_record_holds() {
        let sleep = record(1, 885, &[(35, &[121])]);

        assert_eq!(
            decode_fitness_record(&sleep),
            Err(Error::ValueOutOfRange {
                field: "sleep_distribution_data_list_count",
                value: 121
            })
        );
    }

    #[test]
    fn maps_the_sleep_types() {
        let types: Vec<_> = [0, 1, 2].into_iter().map(SleepType::from).collect();

        assert_eq!(
            types,
            vec![SleepType::Daytime, SleepType::Night, SleepType::Other(2)]
        );
    }

    #[test]
    fn decodes_a_day_of_heart_rate_slots() {
        let heart_rate = record(
            2,
            350,
            &[
                (9, &[0x48]),
                (296, &[0x4B]),
                (297, &[0x78]),
                (298, &[0x32]),
                (299, &[0x05, 0x00]),
                (301, &[0x3A]),
                (302, &[0x5A]),
                (325, &[0x5B]),
                (326, &[0x37]),
                (349, &[0x38]),
            ],
        );

        assert_eq!(
            decode_fitness_record(&heart_rate),
            Ok(FitnessRecord::ContinuousHeartRate(HeartRateDay {
                recorded_at: NOVEMBER_29_2026,
                bpm: ends(72, 75),
                max_bpm: 120,
                min_bpm: 50,
                frequency: 5,
                resting_bpm: 58,
                hourly_max_bpm: ends(90, 91),
                hourly_min_bpm: ends(55, 56),
            }))
        );
    }

    #[test]
    fn decodes_a_day_of_spo2_slots() {
        let spo2 = record(
            4,
            204,
            &[
                (9, &[0x61]),
                (152, &[0x62]),
                (153, &[0x63]),
                (176, &[0x64]),
                (177, &[0x5E]),
                (200, &[0x5F]),
                (201, &[0x64]),
                (202, &[0x5D]),
                (203, &[0x0A]),
            ],
        );

        assert_eq!(
            decode_fitness_record(&spo2),
            Ok(FitnessRecord::ContinuousSpo2(Spo2Day {
                recorded_at: NOVEMBER_29_2026,
                percent: ends(97, 98),
                hourly_max_percent: ends(99, 100),
                hourly_min_percent: ends(94, 95),
                max_percent: 100,
                min_percent: 93,
                frequency: 10,
            }))
        );
    }

    #[test]
    fn decodes_a_spot_spo2_measurement() {
        let spot = record(
            5,
            15,
            &[(9, &[0x28, 0x8E, 0x0B, 0x6B]), (13, &[0x61, 0x00])],
        );

        assert_eq!(
            decode_fitness_record(&spot),
            Ok(FitnessRecord::SpotSpo2(SpotSpo2 {
                at: UnixSeconds(1_795_919_400),
                percent: 97,
            }))
        );
    }

    #[test]
    fn decodes_a_day_of_stress_slots() {
        let stress = record(
            6,
            156,
            &[
                (9, &[0x28]),
                (152, &[0x29]),
                (153, &[0x50]),
                (154, &[0x0A]),
                (155, &[0x0A]),
            ],
        );

        assert_eq!(
            decode_fitness_record(&stress),
            Ok(FitnessRecord::ContinuousStress(StressDay {
                recorded_at: NOVEMBER_29_2026,
                values: ends(40, 41),
                max: 80,
                min: 10,
                frequency: 10,
            }))
        );
    }

    #[test]
    fn rejects_an_all_day_record_with_slots_of_no_length() {
        let stress = record(6, 156, &[(9, &[0x28])]);

        assert_eq!(
            decode_fitness_record(&stress),
            Err(Error::ValueOutOfRange {
                field: "stress_frequency",
                value: 0
            })
        );
    }

    #[test]
    fn decodes_a_day_of_standing_hours() {
        let standing = record(11, 34, &[(9, &[0x01]), (32, &[0x02]), (33, &[0x3C])]);

        assert_eq!(
            decode_fitness_record(&standing),
            Ok(FitnessRecord::EffectiveStanding(StandingDay {
                recorded_at: NOVEMBER_29_2026,
                hourly: ends(1, 2),
                frequency: 60,
            }))
        );
    }

    #[test]
    fn decodes_activity_duration_for_the_day_and_each_category() {
        let activity = record(
            12,
            76,
            &[
                (9, &[0x05]),
                (32, &[0x06]),
                (33, &[0x3C]),
                (34, &[0x02, 0x01]),
                (36, &[0x32]),
                (37, &[0x64, 0x00, 0x01]),
                (40, &[0x65, 0x00, 0x02]),
                (43, &[0x66, 0x00, 0x03]),
                (46, &[0x67, 0x00, 0x04]),
                (49, &[0x68, 0x00, 0x05]),
                (52, &[0x69, 0x00, 0x06]),
                (55, &[0x6A, 0x00, 0x07]),
                (58, &[0x6B, 0x00, 0x08]),
                (61, &[0x6C, 0x00, 0x09]),
                (64, &[0x6D, 0x00, 0x0A]),
                (67, &[0x6E, 0x00, 0x0B]),
                (70, &[0x6F, 0x00, 0x0C]),
                (73, &[0x70, 0x00, 0x0D]),
            ],
        );
        let share = |time, percent| ActivityShare { time, percent };

        assert_eq!(
            decode_fitness_record(&activity),
            Ok(FitnessRecord::ActivityDuration(ActivityDurationDay {
                recorded_at: NOVEMBER_29_2026,
                hourly: ends(5, 6),
                frequency: 60,
                day: share(258, 50),
                categories: CategoryShares {
                    running: share(100, 1),
                    walking: share(101, 2),
                    cycling: share(102, 3),
                    swimming: share(103, 4),
                    fitness_exercise: share(104, 5),
                    outdoor: share(105, 6),
                    ball_game: share(106, 7),
                    yoga: share(107, 8),
                    winter: share(108, 9),
                    dance_movement: share(109, 10),
                    aquatic: share(110, 11),
                    leisure: share(111, 12),
                    other: share(112, 13),
                },
            }))
        );
    }

    #[test]
    fn decodes_each_drink_with_a_signed_amount() {
        let water = record(
            24,
            25,
            &[
                (9, &[0x0C, 0x00, 0x00, 0x00]),
                (13, &[0x28, 0x8E, 0x0B, 0x6B, 0xFA, 0x00]),
                (19, &[0x38, 0x9C, 0x0B, 0x6B, 0xCE, 0xFF]),
            ],
        );

        assert_eq!(
            decode_fitness_record(&water),
            Ok(FitnessRecord::DrinkWater(vec![
                WaterIntake {
                    at: UnixSeconds(1_795_919_400),
                    amount: 250
                },
                WaterIntake {
                    at: UnixSeconds(1_795_923_000),
                    amount: -50
                },
            ]))
        );
    }

    #[test]
    fn skips_drinks_whose_byte_count_is_not_whole_entries() {
        let water = record(24, 25, &[(9, &[0x07, 0x00, 0x00, 0x00])]);

        assert_eq!(
            decode_fitness_record(&water),
            Ok(FitnessRecord::DrinkWater(vec![]))
        );
    }

    #[test]
    fn rejects_drinks_running_past_the_record() {
        let water = record(24, 19, &[(9, &[0x0C, 0x00, 0x00, 0x00])]);

        assert_eq!(
            decode_fitness_record(&water),
            Err(Error::TooShort {
                what: "drink-water record",
                length: 19,
                minimum: 25
            })
        );
    }

    #[test]
    fn rejects_a_record_shorter_than_its_struct() {
        assert_eq!(
            decode_fitness_record(&record(0, 283, &[])),
            Err(Error::TooShort {
                what: "daily record",
                length: 283,
                minimum: 284
            })
        );
    }

    #[test]
    fn rejects_a_record_shorter_than_its_key() {
        assert_eq!(
            decode_fitness_record(&[0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x00, 0x00]),
            Err(Error::TooShort {
                what: "record key",
                length: 8,
                minimum: 9
            })
        );
    }

    #[test]
    fn rejects_a_kind_without_a_layout() {
        assert_eq!(
            decode_fitness_record(&record(8, 20, &[])),
            Err(Error::UnsupportedRecord {
                kind: 8,
                version: 1
            })
        );
    }

    #[test]
    fn rejects_a_struct_version_other_than_1() {
        let mut daily = record(0, 284, &[]);
        daily[8] = 2;

        assert_eq!(
            decode_fitness_record(&daily),
            Err(Error::UnsupportedRecord {
                kind: 0,
                version: 2
            })
        );
    }
}
