use super::history::{FITNESS_CLASS, LAST_HOUR, OLDEST_DAY_OFFSET};
use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SleepStage};
use crate::time::{LocalDay, MinuteOfDay, UnixSeconds};

const GET_SLEEP: u8 = 0x0C;
const WINDOW_START_HOUR: u8 = 12;
const BYTES_PER_HOUR: usize = 15;
const MINUTES_PER_BYTE: usize = 4;
const STAGE_BITS: usize = 2;
const STAGE_MASK: u8 = 0b11;
const MINUTES_PER_DAY: u16 = 24 * 60;
const SECONDS_PER_MINUTE: u32 = 60;

/// Consecutive minutes in one stage; a span may run past midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSpan {
    pub starts_at: MinuteOfDay,
    pub minutes: u16,
    pub stage: SleepStage,
}

/// One noon-to-noon sleep window, `window_offset` windows back, from 12:00 up to `end_hour`.
pub fn sleep_window_request(window_offset: u8, end_hour: u8) -> Result<Vec<u8>, Error> {
    if window_offset > OLDEST_DAY_OFFSET {
        return Err(Error::InvalidDayOffset {
            day_offset: window_offset,
        });
    }
    if end_hour > LAST_HOUR {
        return Err(Error::InvalidHourRange {
            start_hour: WINDOW_START_HOUR,
            end_hour,
        });
    }
    encode_frame(
        FITNESS_CLASS,
        GET_SLEEP,
        &[window_offset, WINDOW_START_HOUR, end_hour],
    )
}

/// 15 bytes per hour from 12:00; each byte packs four minutes as 2-bit stages, most significant first.
/// An hour without a light or deep minute is not sleep, as the vendor app counts it, so it is left out.
pub fn decode_sleep_window(payload: &[u8]) -> Result<Vec<SleepSpan>, Error> {
    if !payload.len().is_multiple_of(BYTES_PER_HOUR) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: BYTES_PER_HOUR,
        });
    }
    let window_start = MinuteOfDay::at(u16::from(WINDOW_START_HOUR), 0).0;
    let mut spans: Vec<SleepSpan> = Vec::new();
    let mut previous = None;
    for (minute, stage) in (window_start..).zip(asleep_minutes(payload)) {
        match (stage, spans.last_mut()) {
            (Some(stage), Some(span)) if previous == Some(stage) => span.minutes += 1,
            (Some(stage), _) => spans.push(SleepSpan {
                starts_at: MinuteOfDay(minute % MINUTES_PER_DAY),
                minutes: 1,
                stage,
            }),
            (None, _) => {}
        }
        previous = stage;
    }
    Ok(spans)
}

/// Anchors a window's spans on `window_day`, the day its noon falls on; spans before noon belong to the next morning.
pub fn sleep_window_samples(
    window_day: LocalDay,
    spans: &[SleepSpan],
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let window_start = MinuteOfDay::at(u16::from(WINDOW_START_HOUR), 0).0;
    spans
        .iter()
        .map(|span| {
            let minutes_from_window_day = if span.starts_at.0 < window_start {
                u32::from(span.starts_at.0) + u32::from(MINUTES_PER_DAY)
            } else {
                u32::from(span.starts_at.0)
            };
            let start = window_day
                .instant(minutes_from_window_day)
                .ok_or(InstantOutOfRange)?;
            let end = start
                .0
                .checked_add(u32::from(span.minutes) * SECONDS_PER_MINUTE)
                .ok_or(InstantOutOfRange)?;
            Ok(Sample {
                start,
                end: UnixSeconds(end),
                measurement: Measurement::Sleep(span.stage),
            })
        })
        .collect()
}

/// Each minute's stage, or `None` in an hour that is not sleep.
fn asleep_minutes(payload: &[u8]) -> impl Iterator<Item = Option<SleepStage>> {
    let (hours, _) = payload.as_chunks::<BYTES_PER_HOUR>();
    hours.iter().flat_map(|hour| {
        let asleep = hour_stages(hour).any(is_sleep);
        hour_stages(hour).map(move |stage| asleep.then_some(stage))
    })
}

fn hour_stages(hour: &[u8]) -> impl Iterator<Item = SleepStage> {
    hour.iter().flat_map(|&byte| stages(byte))
}

fn is_sleep(stage: SleepStage) -> bool {
    matches!(stage, SleepStage::Light | SleepStage::Deep)
}

fn stages(byte: u8) -> impl Iterator<Item = SleepStage> {
    (0..MINUTES_PER_BYTE)
        .rev()
        .map(move |pair| SleepStage::from((byte >> (pair * STAGE_BITS)) & STAGE_MASK))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_a_window_from_noon_to_the_end_hour() {
        assert_eq!(
            sleep_window_request(1, 11),
            Ok(vec![0x01, 0x0C, 0x07, 0x00, 0x01, 0x0C, 0x0B])
        );
    }

    #[test]
    fn rejects_a_window_older_than_six_back() {
        assert_eq!(
            sleep_window_request(7, 11),
            Err(Error::InvalidDayOffset { day_offset: 7 })
        );
    }

    #[test]
    fn rejects_an_end_hour_past_23() {
        assert_eq!(
            sleep_window_request(0, 24),
            Err(Error::InvalidHourRange {
                start_hour: 12,
                end_hour: 24
            })
        );
    }

    #[test]
    fn reads_four_minutes_per_byte_most_significant_first_and_merges_runs() {
        let mut payload = vec![0b0101_1010];
        payload.extend([0b0101_0101; 14]);

        assert_eq!(
            decode_sleep_window(&payload),
            Ok(vec![
                SleepSpan {
                    starts_at: MinuteOfDay(720),
                    minutes: 2,
                    stage: SleepStage::Light
                },
                SleepSpan {
                    starts_at: MinuteOfDay(722),
                    minutes: 2,
                    stage: SleepStage::Deep
                },
                SleepSpan {
                    starts_at: MinuteOfDay(724),
                    minutes: 56,
                    stage: SleepStage::Light
                },
            ])
        );
    }

    #[test]
    fn continues_past_midnight_into_the_morning() {
        let mut payload = vec![0b0000_0000; 12 * BYTES_PER_HOUR];
        payload.extend([0b1010_1010; BYTES_PER_HOUR]);
        let spans = decode_sleep_window(&payload).unwrap();

        assert_eq!(
            spans.last(),
            Some(&SleepSpan {
                starts_at: MinuteOfDay(0),
                minutes: 60,
                stage: SleepStage::Deep
            })
        );
    }

    #[test]
    fn leaves_out_hours_without_light_or_deep_sleep_and_splits_runs_there() {
        let mut payload = vec![0b0100_0000];
        payload.extend([0; 2 * BYTES_PER_HOUR - 1]);
        payload.extend([0; BYTES_PER_HOUR - 1]);
        payload.push(0b0000_0001);
        let span = |starts_at, minutes, stage| SleepSpan {
            starts_at: MinuteOfDay(starts_at),
            minutes,
            stage,
        };

        assert_eq!(
            decode_sleep_window(&payload),
            Ok(vec![
                span(720, 1, SleepStage::Light),
                span(721, 59, SleepStage::Awake),
                span(840, 59, SleepStage::Awake),
                span(899, 1, SleepStage::Light),
            ])
        );
    }

    #[test]
    fn anchors_evening_spans_on_the_window_day_and_morning_spans_on_the_next() {
        let window_day = LocalDay {
            date: crate::time::LocalDate {
                year: 2026,
                month: 11,
                day: 28,
            },
            offset: crate::time::UtcOffset { minutes: 330 },
        };
        let spans = [
            SleepSpan {
                starts_at: MinuteOfDay(1_380),
                minutes: 60,
                stage: SleepStage::Light,
            },
            SleepSpan {
                starts_at: MinuteOfDay(0),
                minutes: 60,
                stage: SleepStage::Deep,
            },
        ];

        assert_eq!(
            sleep_window_samples(window_day, &spans),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_887_000),
                    end: UnixSeconds(1_795_890_600),
                    measurement: Measurement::Sleep(SleepStage::Light),
                },
                Sample {
                    start: UnixSeconds(1_795_890_600),
                    end: UnixSeconds(1_795_894_200),
                    measurement: Measurement::Sleep(SleepStage::Deep),
                },
            ])
        );
    }

    #[test]
    fn rejects_a_payload_that_splits_an_hour() {
        assert_eq!(
            decode_sleep_window(&[0; 14]),
            Err(Error::InvalidRecordLength {
                length: 14,
                record_length: 15
            })
        );
    }
}
