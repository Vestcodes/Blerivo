use super::history::{FITNESS_CLASS, LAST_HOUR, OLDEST_DAY_OFFSET};
use super::{Error, encode_frame};
use crate::readings::SleepStage;
use crate::time::MinuteOfDay;

const GET_SLEEP: u8 = 0x0C;
const WINDOW_START_HOUR: u8 = 12;
const BYTES_PER_HOUR: usize = 15;
const MINUTES_PER_BYTE: usize = 4;
const STAGE_BITS: usize = 2;
const STAGE_MASK: u8 = 0b11;
const MINUTES_PER_DAY: u16 = 24 * 60;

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
pub fn decode_sleep_window(payload: &[u8]) -> Result<Vec<SleepSpan>, Error> {
    if !payload.len().is_multiple_of(BYTES_PER_HOUR) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: BYTES_PER_HOUR,
        });
    }
    let window_start = MinuteOfDay::at(u16::from(WINDOW_START_HOUR), 0).0;
    let mut spans: Vec<SleepSpan> = Vec::new();
    for (minute, stage) in (window_start..).zip(payload.iter().flat_map(|&byte| stages(byte))) {
        match spans.last_mut() {
            Some(span) if span.stage == stage => span.minutes += 1,
            _ => spans.push(SleepSpan {
                starts_at: MinuteOfDay(minute % MINUTES_PER_DAY),
                minutes: 1,
                stage,
            }),
        }
    }
    Ok(spans)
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
