use super::Error;
use super::clock::unpack_date;
use super::report::{value_head, value_range};
use crate::readings::{
    HeartRateSample, InstantOutOfRange, Measurement, Sample, SleepStage, StepSample,
    heart_rate_samples, step_samples,
};
use crate::time::{LocalDate, LocalDay, MinuteOfDay, UnixSeconds, UtcOffset};

const SLOTS_OFFSET: usize = 4;
const STEPS_SLOT_COUNT_MASK: u8 = 0x1F;
const STEPS_SLOT_LENGTH: usize = 2;
const MINUTES_PER_STEPS_SLOT: u16 = 60;
const SEGMENTS_OFFSET: usize = 3;
const SEGMENT_LENGTH: usize = 2;
const SEGMENT_HOUR_SHIFT: u16 = 11;
const SEGMENT_MINUTE_SHIFT: u16 = 5;
const SEGMENT_MINUTE_MASK: u16 = 0x3F;
const SEGMENT_STAGE_MASK: u16 = 0x0F;
const HEART_RATE_SLOT_COUNT: usize = 288;
const MINUTES_PER_HEART_RATE_SLOT: u16 = 5;
const NO_HEART_RATE: u8 = 0;
const EVENING_START: MinuteOfDay = MinuteOfDay(15 * 60);
const MINUTES_PER_DAY: u32 = 24 * 60;

/// One day's steps per slot from midnight; the vendor app reads each slot as an hour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailySteps {
    pub date: LocalDate,
    pub slots: Vec<StepSample>,
}

impl DailySteps {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.date,
            offset,
        };
        step_samples(day, &self.slots, MINUTES_PER_STEPS_SLOT)
    }
}

/// Starts from 15:00 are on `date` and earlier ones on the next day, as the vendor app places them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepNight {
    pub date: LocalDate,
    pub segments: Vec<SleepSegment>,
}

/// A stage that lasts until the next segment starts; the last start marks waking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSegment {
    pub starts_at: MinuteOfDay,
    pub stage: SleepStage,
}

impl SleepNight {
    /// Each stage runs until the next start; a span that runs backwards is dropped.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let evening = LocalDay {
            date: self.date,
            offset,
        };
        let starts = self
            .segments
            .iter()
            .map(|segment| segment_instant(evening, segment.starts_at))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self
            .segments
            .iter()
            .zip(&starts)
            .zip(starts.iter().skip(1))
            .filter(|((_, start), end)| end > start)
            .map(|((segment, &start), &end)| Sample {
                start,
                end,
                measurement: Measurement::Sleep(segment.stage),
            })
            .collect())
    }
}

fn segment_instant(
    evening: LocalDay,
    starts_at: MinuteOfDay,
) -> Result<UnixSeconds, InstantOutOfRange> {
    let minutes = u32::from(starts_at.0);
    let minutes = if starts_at >= EVENING_START {
        minutes
    } else {
        minutes + MINUTES_PER_DAY
    };
    evening.instant(minutes).ok_or(InstantOutOfRange)
}

/// Non-empty 5-minute slots from midnight, keeping the 1 to 44 bpm the vendor rejects a day for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateDay {
    pub date: LocalDate,
    pub readings: Vec<HeartRateSample>,
}

impl HeartRateDay {
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.date,
            offset,
        };
        heart_rate_samples(day, &self.readings, MINUTES_PER_HEART_RATE_SLOT)
    }
}

/// Byte 2 is not documented; byte 3 holds the slot count in its low five bits.
pub(super) fn decode_daily_steps(value: &[u8]) -> Result<DailySteps, Error> {
    let [date_high, date_low, _, slot_count] = value_head(value)?;
    let slot_count = usize::from(slot_count & STEPS_SLOT_COUNT_MASK);
    let slots = value_range(value, SLOTS_OFFSET, slot_count * STEPS_SLOT_LENGTH)?;
    let (slots, _) = slots.as_chunks::<STEPS_SLOT_LENGTH>();
    Ok(DailySteps {
        date: unpack_date(u16::from_be_bytes([date_high, date_low]))?,
        slots: slots
            .iter()
            .zip((0..).step_by(usize::from(MINUTES_PER_STEPS_SLOT)))
            .map(|(slot, minute)| StepSample {
                starts_at: MinuteOfDay(minute),
                steps: u16::from_be_bytes(*slot),
            })
            .collect(),
    })
}

pub(super) fn decode_sleep_night(value: &[u8]) -> Result<SleepNight, Error> {
    let [date_high, date_low, segment_count] = value_head(value)?;
    let segments = value_range(
        value,
        SEGMENTS_OFFSET,
        usize::from(segment_count) * SEGMENT_LENGTH,
    )?;
    let (segments, _) = segments.as_chunks::<SEGMENT_LENGTH>();
    Ok(SleepNight {
        date: unpack_date(u16::from_be_bytes([date_high, date_low]))?,
        segments: segments
            .iter()
            .map(|segment| sleep_segment(u16::from_be_bytes(*segment)))
            .collect(),
    })
}

/// Hour (5 bits), minute (6), an unused bit, then the stage (4).
fn sleep_segment(packed: u16) -> SleepSegment {
    SleepSegment {
        starts_at: MinuteOfDay::at(
            packed >> SEGMENT_HOUR_SHIFT,
            packed >> SEGMENT_MINUTE_SHIFT & SEGMENT_MINUTE_MASK,
        ),
        stage: sleep_stage((packed & SEGMENT_STAGE_MASK) as u8),
    }
}

/// Code 1 is not described by the vendor, which shows it as awake.
fn sleep_stage(code: u8) -> SleepStage {
    match code {
        2 => SleepStage::Light,
        3 => SleepStage::Deep,
        4 => SleepStage::Awake,
        6 => SleepStage::Rem,
        other => SleepStage::Unknown(other),
    }
}

/// Bytes 2 and 3 are not read by the vendor.
pub(super) fn decode_heart_rate_day(value: &[u8]) -> Result<HeartRateDay, Error> {
    let [date_high, date_low] = value_head(value)?;
    let slots = value_range(value, SLOTS_OFFSET, HEART_RATE_SLOT_COUNT)?;
    Ok(HeartRateDay {
        date: unpack_date(u16::from_be_bytes([date_high, date_low]))?,
        readings: slots
            .iter()
            .zip((0..).step_by(usize::from(MINUTES_PER_HEART_RATE_SLOT)))
            .filter(|(bpm, _)| **bpm != NO_HEART_RATE)
            .map(|(&bpm, minute)| HeartRateSample {
                starts_at: MinuteOfDay(minute),
                bpm,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_28_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 28,
    };
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn segment(hour: u16, minute: u16, stage: SleepStage) -> SleepSegment {
        SleepSegment {
            starts_at: MinuteOfDay::at(hour, minute),
            stage,
        }
    }

    fn night(segments: Vec<SleepSegment>) -> SleepNight {
        SleepNight {
            date: NOVEMBER_28_2026,
            segments,
        }
    }

    fn sleep(start: u32, end: u32, stage: SleepStage) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        }
    }

    fn steps(minute: u16, steps: u16) -> StepSample {
        StepSample {
            starts_at: MinuteOfDay(minute),
            steps,
        }
    }

    #[test]
    fn decodes_hourly_step_slots_from_the_masked_count() {
        let value = [0x35, 0x7C, 0x00, 0xE3, 0x00, 0x64, 0x00, 0x00, 0x00, 0xFA];

        assert_eq!(
            decode_daily_steps(&value),
            Ok(DailySteps {
                date: NOVEMBER_28_2026,
                slots: vec![steps(0, 100), steps(60, 0), steps(120, 250)],
            })
        );
    }

    #[test]
    fn rejects_steps_with_fewer_slots_than_counted() {
        let value = [0x35, 0x7C, 0x00, 0x03, 0x00, 0x64, 0x00, 0x00];

        assert_eq!(
            decode_daily_steps(&value),
            Err(Error::ValueTooShort {
                length: 8,
                minimum: 10
            })
        );
    }

    #[test]
    fn rejects_a_report_dated_before_2017() {
        let value = [0x20, 0x21, 0x00, 0x00];

        assert_eq!(
            decode_daily_steps(&value),
            Err(Error::InvalidDate {
                year: 2016,
                month: 1,
                day: 1
            })
        );
    }

    #[test]
    fn decodes_sleep_segments_ignoring_the_unused_bit() {
        let value = [0x35, 0x7C, 0x03, 0xBB, 0xD2, 0x11, 0xE3, 0x35, 0xA4];

        assert_eq!(
            decode_sleep_night(&value),
            Ok(SleepNight {
                date: NOVEMBER_28_2026,
                segments: vec![
                    SleepSegment {
                        starts_at: MinuteOfDay::at(23, 30),
                        stage: SleepStage::Light
                    },
                    SleepSegment {
                        starts_at: MinuteOfDay::at(2, 15),
                        stage: SleepStage::Deep
                    },
                    SleepSegment {
                        starts_at: MinuteOfDay::at(6, 45),
                        stage: SleepStage::Awake
                    },
                ],
            })
        );
    }

    #[test]
    fn rejects_a_night_with_fewer_segments_than_counted() {
        assert_eq!(
            decode_sleep_night(&[0x35, 0x7C, 0x02, 0xBB, 0xD2]),
            Err(Error::ValueTooShort {
                length: 5,
                minimum: 7
            })
        );
    }

    #[test]
    fn maps_every_documented_sleep_stage_code() {
        let stages: Vec<SleepStage> = [2, 3, 4, 6, 1].into_iter().map(sleep_stage).collect();

        assert_eq!(
            stages,
            vec![
                SleepStage::Light,
                SleepStage::Deep,
                SleepStage::Awake,
                SleepStage::Rem,
                SleepStage::Unknown(1)
            ]
        );
    }

    #[test]
    fn places_heart_rate_slots_five_minutes_apart_and_skips_empty_ones() {
        let mut value = vec![0x35, 0x7C, 0xFF, 0xFF, 72];
        value.extend([0; 286]);
        value.push(80);

        assert_eq!(
            decode_heart_rate_day(&value),
            Ok(HeartRateDay {
                date: NOVEMBER_28_2026,
                readings: vec![
                    HeartRateSample {
                        starts_at: MinuteOfDay(0),
                        bpm: 72
                    },
                    HeartRateSample {
                        starts_at: MinuteOfDay(1_435),
                        bpm: 80
                    },
                ],
            })
        );
    }

    #[test]
    fn rejects_a_heart_rate_day_short_of_288_slots() {
        assert_eq!(
            decode_heart_rate_day(&[0x35, 0x7C, 0x00, 0x00, 72]),
            Err(Error::ValueTooShort {
                length: 5,
                minimum: 292
            })
        );
    }

    #[test]
    fn anchors_each_step_slot_as_an_hour_of_the_local_day() {
        let day = DailySteps {
            date: NOVEMBER_28_2026,
            slots: vec![steps(60, 250)],
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_807_800),
                end: UnixSeconds(1_795_811_400),
                measurement: Measurement::StepCount(250),
            }])
        );
    }

    #[test]
    fn anchors_each_heart_rate_slot_as_five_minutes_of_the_local_day() {
        let day = HeartRateDay {
            date: NOVEMBER_28_2026,
            readings: vec![HeartRateSample {
                starts_at: MinuteOfDay(1_435),
                bpm: 80,
            }],
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_890_300),
                end: UnixSeconds(1_795_890_600),
                measurement: Measurement::HeartRate { bpm: 80 },
            }])
        );
    }

    #[test]
    fn places_evening_starts_on_the_date_and_ends_at_the_wake_time_next_morning() {
        let night = night(vec![
            segment(23, 30, SleepStage::Light),
            segment(2, 15, SleepStage::Deep),
            segment(6, 45, SleepStage::Awake),
        ]);

        assert_eq!(
            night.samples(INDIA),
            Ok(vec![
                sleep(1_795_888_800, 1_795_898_700, SleepStage::Light),
                sleep(1_795_898_700, 1_795_914_900, SleepStage::Deep),
            ])
        );
    }

    #[test]
    fn keeps_a_start_at_15_00_on_the_date() {
        let night = night(vec![
            segment(15, 0, SleepStage::Light),
            segment(16, 0, SleepStage::Awake),
        ]);

        assert_eq!(
            night.samples(INDIA),
            Ok(vec![sleep(1_795_858_200, 1_795_861_800, SleepStage::Light)])
        );
    }

    #[test]
    fn drops_a_span_that_runs_backwards() {
        let night = night(vec![
            segment(23, 0, SleepStage::Light),
            segment(22, 0, SleepStage::Deep),
            segment(23, 30, SleepStage::Awake),
        ]);

        assert_eq!(
            night.samples(INDIA),
            Ok(vec![sleep(1_795_883_400, 1_795_888_800, SleepStage::Deep)])
        );
    }

    #[test]
    fn rejects_a_night_before_1970() {
        let night = SleepNight {
            date: LocalDate {
                year: 1969,
                month: 12,
                day: 31,
            },
            segments: vec![segment(15, 0, SleepStage::Light)],
        };

        assert_eq!(
            night.samples(UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }
}
