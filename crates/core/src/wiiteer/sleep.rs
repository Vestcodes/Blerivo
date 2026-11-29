use super::history::{SleepNight, SleepSegment};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SleepStage};
use crate::time::{LocalDay, UtcOffset};

const MINUTES_PER_HOUR: u16 = 60;
const MINUTES_PER_DAY: u32 = 1_440;
const NOON_HOUR: u16 = 12;

#[derive(Debug, Clone, Copy)]
struct StageFrom {
    minutes_after_base_midnight: u32,
    stage: SleepStage,
}

impl SleepNight {
    /// The header date is the morning the night ends; a night that starts after noon began the evening before.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let Some(first) = self.segments.first() else {
            return Ok(Vec::new());
        };
        let began_the_evening_before = hour_of(first) > NOON_HOUR;
        let base_date = if began_the_evening_before {
            self.date.days_before(1)
        } else {
            self.date
        };
        let base_day = LocalDay {
            date: base_date,
            offset,
        };
        let timeline: Vec<StageFrom> = self
            .segments
            .iter()
            .map(|segment| stage_from(segment, began_the_evening_before))
            .collect();
        timeline
            .windows(2)
            .filter(|pair| lasts_until_next_time(pair[0], pair[1]) && is_known_stage(pair[0]))
            .map(|pair| stage_sample(base_day, pair[0], pair[1]))
            .collect()
    }
}

fn hour_of(segment: &SleepSegment) -> u16 {
    segment.starts_at.0 / MINUTES_PER_HOUR
}

/// After an evening start, a morning hour is already on the header date.
fn stage_from(segment: &SleepSegment, began_the_evening_before: bool) -> StageFrom {
    let past_midnight = began_the_evening_before && hour_of(segment) < NOON_HOUR;
    let day_shift = if past_midnight { MINUTES_PER_DAY } else { 0 };
    StageFrom {
        minutes_after_base_midnight: day_shift + u32::from(segment.starts_at.0),
        stage: segment.stage,
    }
}

fn lasts_until_next_time(stage: StageFrom, next: StageFrom) -> bool {
    next.minutes_after_base_midnight > stage.minutes_after_base_midnight
}

/// Stage code 0 and any code the facts don't name are gaps in the night.
fn is_known_stage(stage: StageFrom) -> bool {
    !matches!(stage.stage, SleepStage::Unknown(_))
}

fn stage_sample(
    day: LocalDay,
    stage: StageFrom,
    next: StageFrom,
) -> Result<Sample, InstantOutOfRange> {
    Ok(Sample {
        start: day
            .instant(stage.minutes_after_base_midnight)
            .ok_or(InstantOutOfRange)?,
        end: day
            .instant(next.minutes_after_base_midnight)
            .ok_or(InstantOutOfRange)?,
        measurement: Measurement::Sleep(stage.stage),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, MinuteOfDay, UnixSeconds};

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };

    fn segment(hour: u16, minute: u16, code: u8) -> SleepSegment {
        let stage = match code {
            1 => SleepStage::Deep,
            2 => SleepStage::Light,
            3 => SleepStage::Awake,
            other => SleepStage::Unknown(other),
        };
        SleepSegment {
            starts_at: MinuteOfDay::at(hour, minute),
            stage,
        }
    }

    fn night_of(date: LocalDate, segments: Vec<SleepSegment>) -> SleepNight {
        SleepNight {
            date,
            score: 80,
            light_minutes: 0,
            deep_minutes: 0,
            awake_minutes: 0,
            wake_count: 0,
            segments,
        }
    }

    fn stage_span(start: u32, end: u32, stage: SleepStage) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        }
    }

    #[test]
    fn places_an_evening_start_on_the_day_before_the_header_date() {
        let night = night_of(
            NOVEMBER_29_2026,
            vec![segment(23, 10, 2), segment(1, 30, 1), segment(6, 45, 3)],
        );

        assert_eq!(
            night.samples(INDIA),
            Ok(vec![
                stage_span(1_795_887_600, 1_795_896_000, SleepStage::Light),
                stage_span(1_795_896_000, 1_795_914_900, SleepStage::Deep),
            ])
        );
    }

    #[test]
    fn keeps_a_start_after_midnight_on_the_header_date() {
        let night = night_of(
            NOVEMBER_29_2026,
            vec![segment(2, 0, 2), segment(5, 0, 1), segment(7, 0, 3)],
        );

        assert_eq!(
            night.samples(INDIA),
            Ok(vec![
                stage_span(1_795_897_800, 1_795_908_600, SleepStage::Light),
                stage_span(1_795_908_600, 1_795_915_800, SleepStage::Deep),
            ])
        );
    }

    #[test]
    fn treats_a_start_at_noon_as_not_after_noon() {
        let night = night_of(NOVEMBER_29_2026, vec![segment(12, 0, 2), segment(13, 0, 3)]);

        assert_eq!(
            night.samples(INDIA),
            Ok(vec![stage_span(
                1_795_933_800,
                1_795_937_400,
                SleepStage::Light
            )])
        );
    }

    #[test]
    fn leaves_a_gap_for_stage_zero() {
        let night = night_of(
            NOVEMBER_29_2026,
            vec![
                segment(23, 0, 2),
                segment(23, 30, 0),
                segment(0, 10, 1),
                segment(6, 0, 3),
            ],
        );

        assert_eq!(
            night.samples(INDIA),
            Ok(vec![
                stage_span(1_795_887_000, 1_795_888_800, SleepStage::Light),
                stage_span(1_795_891_200, 1_795_912_200, SleepStage::Deep),
            ])
        );
    }

    #[test]
    fn leaves_a_gap_for_a_stage_code_above_three() {
        let night = night_of(NOVEMBER_29_2026, vec![segment(8, 0, 4), segment(9, 0, 3)]);

        assert_eq!(night.samples(INDIA), Ok(Vec::new()));
    }

    #[test]
    fn skips_a_stage_that_ends_when_it_starts() {
        let night = night_of(
            NOVEMBER_29_2026,
            vec![segment(8, 0, 2), segment(8, 0, 1), segment(9, 0, 3)],
        );

        assert_eq!(
            night.samples(INDIA),
            Ok(vec![stage_span(
                1_795_919_400,
                1_795_923_000,
                SleepStage::Deep
            )])
        );
    }

    #[test]
    fn gives_nothing_for_a_single_segment() {
        let night = night_of(NOVEMBER_29_2026, vec![segment(23, 0, 3)]);

        assert_eq!(night.samples(INDIA), Ok(Vec::new()));
    }

    #[test]
    fn gives_nothing_for_a_night_without_segments() {
        assert_eq!(
            night_of(NOVEMBER_29_2026, Vec::new()).samples(INDIA),
            Ok(Vec::new())
        );
    }

    #[test]
    fn rejects_a_night_past_2106() {
        let date = LocalDate {
            year: 2200,
            month: 1,
            day: 1,
        };
        let night = night_of(date, vec![segment(8, 0, 2), segment(9, 0, 3)]);

        assert_eq!(night.samples(INDIA), Err(InstantOutOfRange));
    }
}
