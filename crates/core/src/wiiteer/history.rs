use super::fields::{require_length, u16_be, u32_be};
use super::{Error, encode_frame};
use crate::readings::{
    HeartRateSample, InstantOutOfRange, Measurement, Sample, SleepStage, SlotReading, Spo2Sample,
    kilocalories_from_calories, slot_samples,
};
use crate::time::{LocalDate, LocalDay, MinuteOfDay, UtcOffset};

const GET_HISTORY: u8 = 0x28;
const ACTIVITY: u8 = HistoryKind::Activity as u8;
const SLEEP: u8 = HistoryKind::Sleep as u8;
const HEART_RATE: u8 = HistoryKind::HeartRate as u8;
const SPO2: u8 = HistoryKind::Spo2 as u8;
const YEAR_EPOCH: u16 = 2000;
const MINUTES_PER_HOUR: u16 = 60;
const HOURS_PER_HALF_DAY: u16 = 12;
const HOURS_PER_DAY: usize = 24;
const MORNING_PAGE: u8 = 1;
const AFTERNOON_PAGE: u8 = 2;
const PAGE_OFFSET: usize = 1;
const PAGED_DATE_OFFSET: usize = 2;
const PAGED_DATA_OFFSET: usize = 5;
const ACTIVITY_SLOT_LENGTH: usize = 12;
const ACTIVITY_LENGTH: usize =
    PAGED_DATA_OFFSET + ACTIVITY_SLOT_LENGTH * HOURS_PER_HALF_DAY as usize;
const HEART_RATE_SLOT_MINUTES: u16 = 5;
const HEART_RATE_SLOTS: usize = 144;
const HEART_RATE_LENGTH: usize = PAGED_DATA_OFFSET + HEART_RATE_SLOTS;
const SPO2_DATE_OFFSET: usize = 1;
const SPO2_DATA_OFFSET: usize = 4;
const SPO2_LENGTH: usize = SPO2_DATA_OFFSET + HOURS_PER_DAY;
const SLEEP_SCORE_OFFSET: usize = 5;
const LIGHT_SLEEP_OFFSET: usize = 6;
const DEEP_SLEEP_OFFSET: usize = 8;
const AWAKE_OFFSET: usize = 10;
const WAKE_COUNT_OFFSET: usize = 26;
const SEGMENT_COUNT_OFFSET: usize = 27;
const SEGMENTS_OFFSET: usize = 28;
const SEGMENT_LENGTH: usize = 3;
const NO_READING: u8 = 0;

/// What a history request asks for; `All` makes the watch send every kind in turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryKind {
    Activity = 0x0A,
    Sleep = 0x0B,
    HeartRate = 0x0C,
    All = 0x0D,
    Spo2 = 0x11,
}

/// History frames come back on characteristic 1216, one frame per half day, night or day.
pub fn history_request(kind: HistoryKind) -> Vec<u8> {
    encode_frame(GET_HISTORY, &[kind as u8]).expect("a one-byte payload always fits a frame")
}

/// One hour's totals; calories are small calories, 1000 to the kcal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HourlyActivity {
    pub starts_at: MinuteOfDay,
    pub steps: u32,
    pub calories: u32,
    pub distance_metres: u32,
}

impl SlotReading for HourlyActivity {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::StepCount(self.steps)
    }
}

/// One hour's distance or energy, which sits in the same slot as the hour's steps.
struct HourlyTotal {
    starts_at: MinuteOfDay,
    measurement: Measurement,
}

impl SlotReading for HourlyTotal {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        self.measurement
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityHalfDay {
    pub date: LocalDate,
    pub hours: Vec<HourlyActivity>,
}

impl ActivityHalfDay {
    /// Steps, then distance, then active energy, each as one sample per hour.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = local_day(self.date, offset);
        let mut samples = slot_samples(day, &self.hours, MINUTES_PER_HOUR)?;
        samples.extend(slot_samples(
            day,
            &self.hourly_totals(distance),
            MINUTES_PER_HOUR,
        )?);
        samples.extend(slot_samples(
            day,
            &self.hourly_totals(active_energy),
            MINUTES_PER_HOUR,
        )?);
        Ok(samples)
    }

    fn hourly_totals(&self, measure: fn(&HourlyActivity) -> Measurement) -> Vec<HourlyTotal> {
        self.hours
            .iter()
            .map(|hour| HourlyTotal {
                starts_at: hour.starts_at,
                measurement: measure(hour),
            })
            .collect()
    }
}

fn distance(hour: &HourlyActivity) -> Measurement {
    Measurement::Distance {
        meters: hour.distance_metres,
    }
}

fn active_energy(hour: &HourlyActivity) -> Measurement {
    Measurement::ActiveEnergy {
        kilocalories: kilocalories_from_calories(hour.calories),
    }
}

/// Five-minute heart rates; slots without a reading are left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateHalfDay {
    pub date: LocalDate,
    pub readings: Vec<HeartRateSample>,
}

impl HeartRateHalfDay {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        slot_samples(
            local_day(self.date, offset),
            &self.readings,
            HEART_RATE_SLOT_MINUTES,
        )
    }
}

/// Hourly SpO2; hours without a reading are left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spo2Day {
    pub date: LocalDate,
    pub readings: Vec<Spo2Sample>,
}

impl Spo2Day {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        slot_samples(
            local_day(self.date, offset),
            &self.readings,
            MINUTES_PER_HOUR,
        )
    }
}

/// The stage from `starts_at` on, until the next segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSegment {
    pub starts_at: MinuteOfDay,
    pub stage: SleepStage,
}

/// One night under the morning it ends; segments keep clock times, which `samples` places on the days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepNight {
    pub date: LocalDate,
    pub score: u8,
    pub light_minutes: u16,
    pub deep_minutes: u16,
    pub awake_minutes: u16,
    pub wake_count: u8,
    pub segments: Vec<SleepSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum History {
    Activity(ActivityHalfDay),
    HeartRate(HeartRateHalfDay),
    Sleep(SleepNight),
    Spo2(Spo2Day),
}

/// Decodes a history frame's payload; byte 0 names its kind.
pub fn decode_history(payload: &[u8]) -> Result<History, Error> {
    require_length(payload, 1)?;
    match payload[0] {
        ACTIVITY => decode_activity(payload).map(History::Activity),
        HEART_RATE => decode_heart_rate(payload).map(History::HeartRate),
        SLEEP => decode_sleep(payload).map(History::Sleep),
        SPO2 => decode_spo2(payload).map(History::Spo2),
        subtype => Err(Error::UnsupportedHistory { subtype }),
    }
}

fn decode_activity(payload: &[u8]) -> Result<ActivityHalfDay, Error> {
    require_length(payload, ACTIVITY_LENGTH)?;
    let first_minute = half_day_start(payload[PAGE_OFFSET])?;
    let (slots, _) =
        payload[PAGED_DATA_OFFSET..ACTIVITY_LENGTH].as_chunks::<ACTIVITY_SLOT_LENGTH>();
    let hours = (first_minute..)
        .step_by(usize::from(MINUTES_PER_HOUR))
        .zip(slots)
        .map(|(minute, slot)| HourlyActivity {
            starts_at: MinuteOfDay(minute),
            steps: u32_be(slot, 0),
            calories: u32_be(slot, 4),
            distance_metres: u32_be(slot, 8),
        })
        .collect();
    Ok(ActivityHalfDay {
        date: date_at(payload, PAGED_DATE_OFFSET),
        hours,
    })
}

fn decode_heart_rate(payload: &[u8]) -> Result<HeartRateHalfDay, Error> {
    require_length(payload, HEART_RATE_LENGTH)?;
    let first_minute = half_day_start(payload[PAGE_OFFSET])?;
    let readings = (first_minute..)
        .step_by(usize::from(HEART_RATE_SLOT_MINUTES))
        .zip(&payload[PAGED_DATA_OFFSET..HEART_RATE_LENGTH])
        .filter(|(_, bpm)| **bpm != NO_READING)
        .map(|(minute, bpm)| HeartRateSample {
            starts_at: MinuteOfDay(minute),
            bpm: *bpm,
        })
        .collect();
    Ok(HeartRateHalfDay {
        date: date_at(payload, PAGED_DATE_OFFSET),
        readings,
    })
}

fn decode_spo2(payload: &[u8]) -> Result<Spo2Day, Error> {
    require_length(payload, SPO2_LENGTH)?;
    let readings = (0..)
        .step_by(usize::from(MINUTES_PER_HOUR))
        .zip(&payload[SPO2_DATA_OFFSET..SPO2_LENGTH])
        .filter(|(_, percent)| **percent != NO_READING)
        .map(|(minute, percent)| Spo2Sample {
            starts_at: MinuteOfDay(minute),
            percent: *percent,
        })
        .collect();
    Ok(Spo2Day {
        date: date_at(payload, SPO2_DATE_OFFSET),
        readings,
    })
}

fn decode_sleep(payload: &[u8]) -> Result<SleepNight, Error> {
    require_length(payload, SEGMENTS_OFFSET)?;
    let segment_count = usize::from(payload[SEGMENT_COUNT_OFFSET]);
    let segments_end = SEGMENTS_OFFSET + segment_count * SEGMENT_LENGTH;
    require_length(payload, segments_end)?;
    let (segments, _) = payload[SEGMENTS_OFFSET..segments_end].as_chunks::<SEGMENT_LENGTH>();
    Ok(SleepNight {
        date: date_at(payload, PAGED_DATE_OFFSET),
        score: payload[SLEEP_SCORE_OFFSET],
        light_minutes: u16_be(payload, LIGHT_SLEEP_OFFSET),
        deep_minutes: u16_be(payload, DEEP_SLEEP_OFFSET),
        awake_minutes: u16_be(payload, AWAKE_OFFSET),
        wake_count: payload[WAKE_COUNT_OFFSET],
        segments: segments
            .iter()
            .map(|[hour, minute, stage]| SleepSegment {
                starts_at: MinuteOfDay::at(u16::from(*hour), u16::from(*minute)),
                stage: sleep_stage(*stage),
            })
            .collect(),
    })
}

/// Wiiteer's own coding: 1 deep, 2 light, 3 awake.
fn sleep_stage(code: u8) -> SleepStage {
    match code {
        1 => SleepStage::Deep,
        2 => SleepStage::Light,
        3 => SleepStage::Awake,
        other => SleepStage::Unknown(other),
    }
}

fn half_day_start(page: u8) -> Result<u16, Error> {
    match page {
        MORNING_PAGE => Ok(0),
        AFTERNOON_PAGE => Ok(HOURS_PER_HALF_DAY * MINUTES_PER_HOUR),
        page => Err(Error::UnknownPage { page }),
    }
}

fn date_at(payload: &[u8], offset: usize) -> LocalDate {
    LocalDate {
        year: YEAR_EPOCH + u16::from(payload[offset]),
        month: payload[offset + 1],
        day: payload[offset + 2],
    }
}

fn local_day(date: LocalDate, offset: UtcOffset) -> LocalDay {
    LocalDay { date, offset }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn activity_page(page: u8) -> Vec<u8> {
        let mut payload = vec![0x0A, page, 26, 11, 29];
        payload.extend([
            0x00, 0x00, 0x04, 0xB0, 0x00, 0x00, 0xAF, 0xC8, 0x00, 0x00, 0x03, 0x84,
        ]);
        payload.extend([0; 120]);
        payload.extend([
            0x00, 0x00, 0x01, 0x2C, 0x00, 0x00, 0x23, 0x28, 0x00, 0x00, 0x00, 0xFA,
        ]);
        payload
    }

    fn heart_rate_afternoon() -> Vec<u8> {
        let mut payload = vec![0x0C, 2, 26, 11, 29, 72];
        payload.extend([0; 142]);
        payload.push(80);
        payload
    }

    fn spo2_day() -> Vec<u8> {
        let mut payload = vec![0x11, 26, 11, 29, 98];
        payload.extend([0; 22]);
        payload.push(95);
        payload
    }

    fn sleep_night() -> Vec<u8> {
        let mut payload = vec![0x0B, 1, 26, 11, 29, 85, 0x00, 0xF0, 0x00, 0x78, 0x00, 0x1E];
        payload.extend([0; 14]);
        payload.extend([2, 3, 23, 10, 2, 1, 30, 1, 6, 45, 3]);
        payload
    }

    #[test]
    fn builds_the_documented_history_requests() {
        let requests: Vec<_> = [
            HistoryKind::All,
            HistoryKind::Activity,
            HistoryKind::Sleep,
            HistoryKind::HeartRate,
            HistoryKind::Spo2,
        ]
        .into_iter()
        .map(history_request)
        .collect();

        assert_eq!(
            requests,
            vec![
                vec![0x00, 0x02, 0x28, 0x0D, 0xED, 0x15],
                vec![0x00, 0x02, 0x28, 0x0A, 0x9D, 0xF2],
                vec![0x00, 0x02, 0x28, 0x0B, 0x8D, 0xD3],
                vec![0x00, 0x02, 0x28, 0x0C, 0xFD, 0x34],
                vec![0x00, 0x02, 0x28, 0x11, 0x3E, 0xA8],
            ]
        );
    }

    #[test]
    fn decodes_the_first_and_last_hour_of_a_morning_page() {
        let Ok(History::Activity(half_day)) = decode_history(&activity_page(1)) else {
            panic!("expected activity history");
        };

        assert_eq!(
            (
                half_day.date,
                half_day.hours.len(),
                half_day.hours[0],
                half_day.hours[11]
            ),
            (
                NOVEMBER_29_2026,
                12,
                HourlyActivity {
                    starts_at: MinuteOfDay(0),
                    steps: 1_200,
                    calories: 45_000,
                    distance_metres: 900
                },
                HourlyActivity {
                    starts_at: MinuteOfDay(660),
                    steps: 300,
                    calories: 9_000,
                    distance_metres: 250
                }
            )
        );
    }

    #[test]
    fn rejects_a_page_that_is_neither_half_of_the_day() {
        assert_eq!(
            decode_history(&activity_page(3)),
            Err(Error::UnknownPage { page: 3 })
        );
    }

    #[test]
    fn rejects_a_cut_activity_page() {
        let page = activity_page(1);

        assert_eq!(
            decode_history(&page[..148]),
            Err(Error::PayloadTooShort {
                length: 148,
                minimum: 149
            })
        );
    }

    #[test]
    fn places_afternoon_heart_rates_five_minutes_apart_and_skips_empty_slots() {
        assert_eq!(
            decode_history(&heart_rate_afternoon()),
            Ok(History::HeartRate(HeartRateHalfDay {
                date: NOVEMBER_29_2026,
                readings: vec![
                    HeartRateSample {
                        starts_at: MinuteOfDay(720),
                        bpm: 72
                    },
                    HeartRateSample {
                        starts_at: MinuteOfDay(1_435),
                        bpm: 80
                    },
                ]
            }))
        );
    }

    #[test]
    fn rejects_a_cut_heart_rate_page() {
        let page = heart_rate_afternoon();

        assert_eq!(
            decode_history(&page[..148]),
            Err(Error::PayloadTooShort {
                length: 148,
                minimum: 149
            })
        );
    }

    #[test]
    fn decodes_hourly_spo2_without_a_page_byte() {
        assert_eq!(
            decode_history(&spo2_day()),
            Ok(History::Spo2(Spo2Day {
                date: NOVEMBER_29_2026,
                readings: vec![
                    Spo2Sample {
                        starts_at: MinuteOfDay(0),
                        percent: 98
                    },
                    Spo2Sample {
                        starts_at: MinuteOfDay(1_380),
                        percent: 95
                    },
                ]
            }))
        );
    }

    #[test]
    fn rejects_a_cut_spo2_day() {
        let day = spo2_day();

        assert_eq!(
            decode_history(&day[..27]),
            Err(Error::PayloadTooShort {
                length: 27,
                minimum: 28
            })
        );
    }

    #[test]
    fn decodes_a_sleep_night_with_its_segments() {
        assert_eq!(
            decode_history(&sleep_night()),
            Ok(History::Sleep(SleepNight {
                date: NOVEMBER_29_2026,
                score: 85,
                light_minutes: 240,
                deep_minutes: 120,
                awake_minutes: 30,
                wake_count: 2,
                segments: vec![
                    SleepSegment {
                        starts_at: MinuteOfDay(1_390),
                        stage: SleepStage::Light
                    },
                    SleepSegment {
                        starts_at: MinuteOfDay(90),
                        stage: SleepStage::Deep
                    },
                    SleepSegment {
                        starts_at: MinuteOfDay(405),
                        stage: SleepStage::Awake
                    },
                ]
            }))
        );
    }

    #[test]
    fn rejects_a_night_with_fewer_segments_than_it_counts() {
        let night = sleep_night();

        assert_eq!(
            decode_history(&night[..34]),
            Err(Error::PayloadTooShort {
                length: 34,
                minimum: 37
            })
        );
    }

    #[test]
    fn rejects_a_night_cut_before_its_segment_count() {
        let night = sleep_night();

        assert_eq!(
            decode_history(&night[..27]),
            Err(Error::PayloadTooShort {
                length: 27,
                minimum: 28
            })
        );
    }

    #[test]
    fn keeps_an_undocumented_sleep_stage_code() {
        assert_eq!(sleep_stage(0), SleepStage::Unknown(0));
    }

    #[test]
    fn rejects_a_request_only_history_kind() {
        assert_eq!(
            decode_history(&[0x0D]),
            Err(Error::UnsupportedHistory { subtype: 0x0D })
        );
    }

    #[test]
    fn rejects_an_empty_history_payload() {
        assert_eq!(
            decode_history(&[]),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    fn hour_of_activity() -> ActivityHalfDay {
        ActivityHalfDay {
            date: NOVEMBER_29_2026,
            hours: vec![HourlyActivity {
                starts_at: MinuteOfDay(0),
                steps: 1_200,
                calories: 45_500,
                distance_metres: 900,
            }],
        }
    }

    fn hour_long(measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(1_795_890_600),
            end: UnixSeconds(1_795_894_200),
            measurement,
        }
    }

    #[test]
    fn turns_an_hour_of_activity_into_an_hour_long_step_sample() {
        assert_eq!(
            hour_of_activity().samples(INDIA).map(|samples| samples[0]),
            Ok(hour_long(Measurement::StepCount(1_200)))
        );
    }

    #[test]
    fn turns_an_hour_of_activity_into_an_hour_long_distance_sample() {
        assert_eq!(
            hour_of_activity().samples(INDIA).map(|samples| samples[1]),
            Ok(hour_long(Measurement::Distance { meters: 900 }))
        );
    }

    #[test]
    fn turns_an_hours_small_calories_into_rounded_kilocalories() {
        assert_eq!(
            hour_of_activity().samples(INDIA).map(|samples| samples[2]),
            Ok(hour_long(Measurement::ActiveEnergy { kilocalories: 46 }))
        );
    }

    #[test]
    fn turns_a_heart_rate_slot_into_a_five_minute_sample() {
        let half_day = HeartRateHalfDay {
            date: NOVEMBER_29_2026,
            readings: vec![HeartRateSample {
                starts_at: MinuteOfDay(720),
                bpm: 72,
            }],
        };

        assert_eq!(
            half_day.samples(INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_933_800),
                end: UnixSeconds(1_795_934_100),
                measurement: Measurement::HeartRate { bpm: 72 }
            }])
        );
    }

    #[test]
    fn turns_an_hourly_spo2_reading_into_an_hour_long_sample() {
        let day = Spo2Day {
            date: NOVEMBER_29_2026,
            readings: vec![Spo2Sample {
                starts_at: MinuteOfDay(1_380),
                percent: 95,
            }],
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_973_400),
                end: UnixSeconds(1_795_977_000),
                measurement: Measurement::OxygenSaturation { percent: 95 }
            }])
        );
    }
}
