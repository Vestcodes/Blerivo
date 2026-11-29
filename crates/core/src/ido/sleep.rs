use super::Error;
use super::bytes::{byte_at, date_at, items_at, u16_at};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SleepStage};
use crate::time::{LocalDate, LocalDateTime, LocalDay, MinuteOfDay, UtcOffset};

const FELL_ASLEEP_OFFSET: usize = 2;
const GOT_UP_OFFSET: usize = 8;
const HOUR_AFTER_DATE: usize = 4;
const MINUTE_AFTER_DATE: usize = 5;
const TOTAL_MINUTES_OFFSET: usize = 14;
const AWAKE_MINUTES_OFFSET: usize = 16;
const LIGHT_MINUTES_OFFSET: usize = 18;
const REM_MINUTES_OFFSET: usize = 20;
const DEEP_MINUTES_OFFSET: usize = 22;
const SCORE_OFFSET: usize = 29;
const ITEM_COUNT_OFFSET: usize = 30;
const AVERAGE_HEART_RATE_OFFSET: usize = 33;
const AVERAGE_SPO2_OFFSET: usize = 34;
const AVERAGE_RESPIRATION_OFFSET: usize = 35;
const HEAD_LENGTH: usize = 40;
const ITEM_LENGTH: usize = 2;
const AWAKE: u8 = 1;
const LIGHT: u8 = 2;
const DEEP: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSpan {
    pub stage: SleepStage,
    pub minutes: u8,
}

/// One night, with times to the minute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepNight {
    pub fell_asleep_at: LocalDateTime,
    pub got_up_at: LocalDateTime,
    pub total_minutes: u16,
    pub awake_minutes: u16,
    pub light_minutes: u16,
    pub rem_minutes: u16,
    pub deep_minutes: u16,
    pub score: u8,
    pub average_bpm: u8,
    pub average_spo2_percent: u8,
    pub average_breaths_per_minute: u8,
    pub spans: Vec<SleepSpan>,
}

impl SleepNight {
    /// Lays the spans end to end from falling asleep, as the vendor app does.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let start = self.fell_asleep_at;
        let night = LocalDay {
            date: LocalDate {
                year: start.year,
                month: start.month,
                day: start.day,
            },
            offset,
        };
        let mut minute =
            u32::from(MinuteOfDay::at(u16::from(start.hour), u16::from(start.minute)).0);
        let mut samples = Vec::with_capacity(self.spans.len());
        for span in &self.spans {
            let span_start = night.instant(minute).ok_or(InstantOutOfRange)?;
            minute += u32::from(span.minutes);
            let span_end = night.instant(minute).ok_or(InstantOutOfRange)?;
            if span_end > span_start {
                samples.push(Sample {
                    start: span_start,
                    end: span_end,
                    measurement: Measurement::Sleep(span.stage),
                });
            }
        }
        Ok(samples)
    }
}

/// Data type 7.
pub fn decode_sleep(record: &[u8]) -> Result<SleepNight, Error> {
    let item_count = usize::from(u16_at(record, ITEM_COUNT_OFFSET)?);
    let spans = items_at::<ITEM_LENGTH>(record, HEAD_LENGTH, item_count * ITEM_LENGTH)?
        .iter()
        .map(|&[stage, minutes]| SleepSpan {
            stage: sleep_stage(stage),
            minutes,
        })
        .collect();
    Ok(SleepNight {
        fell_asleep_at: minute_time_at(record, FELL_ASLEEP_OFFSET)?,
        got_up_at: minute_time_at(record, GOT_UP_OFFSET)?,
        total_minutes: u16_at(record, TOTAL_MINUTES_OFFSET)?,
        awake_minutes: u16_at(record, AWAKE_MINUTES_OFFSET)?,
        light_minutes: u16_at(record, LIGHT_MINUTES_OFFSET)?,
        rem_minutes: u16_at(record, REM_MINUTES_OFFSET)?,
        deep_minutes: u16_at(record, DEEP_MINUTES_OFFSET)?,
        score: byte_at(record, SCORE_OFFSET)?,
        average_bpm: byte_at(record, AVERAGE_HEART_RATE_OFFSET)?,
        average_spo2_percent: byte_at(record, AVERAGE_SPO2_OFFSET)?,
        average_breaths_per_minute: byte_at(record, AVERAGE_RESPIRATION_OFFSET)?,
        spans,
    })
}

/// The vendor app shows every other code as REM, but names no REM code, so those stay unknown.
fn sleep_stage(code: u8) -> SleepStage {
    match code {
        AWAKE => SleepStage::Awake,
        LIGHT => SleepStage::Light,
        DEEP => SleepStage::Deep,
        other => SleepStage::Unknown(other),
    }
}

fn minute_time_at(record: &[u8], offset: usize) -> Result<LocalDateTime, Error> {
    let date = date_at(record, offset)?;
    Ok(LocalDateTime {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: byte_at(record, offset + HOUR_AFTER_DATE)?,
        minute: byte_at(record, offset + MINUTE_AFTER_DATE)?,
        second: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const HEAD: [u8; 40] = [
        0x01, 0x01, 0xEA, 0x07, 0x0B, 0x1C, 0x17, 0x1E, 0xEA, 0x07, 0x0B, 0x1D, 0x07, 0x05, 0xC7,
        0x01, 0x14, 0x00, 0xFA, 0x00, 0x55, 0x00, 0x64, 0x00, 0x03, 0x0A, 0x02, 0x04, 0x00, 0x52,
        0x03, 0x00, 0x00, 0x38, 0x60, 0x0E, 0x00, 0x00, 0x00, 0x00,
    ];
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn night() -> SleepNight {
        let record = [&HEAD[..], &[0x02, 30, 0x03, 45, 0x01, 5]].concat();
        decode_sleep(&record).expect("the fixture is a whole night")
    }

    fn at(day: u8, hour: u8, minute: u8) -> LocalDateTime {
        LocalDateTime {
            year: 2026,
            month: 11,
            day,
            hour,
            minute,
            second: 0,
        }
    }

    #[test]
    fn decodes_the_night_head_and_its_stage_spans() {
        assert_eq!(
            night(),
            SleepNight {
                fell_asleep_at: at(28, 23, 30),
                got_up_at: at(29, 7, 5),
                total_minutes: 455,
                awake_minutes: 20,
                light_minutes: 250,
                rem_minutes: 85,
                deep_minutes: 100,
                score: 82,
                average_bpm: 56,
                average_spo2_percent: 96,
                average_breaths_per_minute: 14,
                spans: vec![
                    SleepSpan {
                        stage: SleepStage::Light,
                        minutes: 30
                    },
                    SleepSpan {
                        stage: SleepStage::Deep,
                        minutes: 45
                    },
                    SleepSpan {
                        stage: SleepStage::Awake,
                        minutes: 5
                    },
                ],
            }
        );
    }

    #[test]
    fn keeps_a_stage_code_the_vendor_does_not_name() {
        assert_eq!(sleep_stage(4), SleepStage::Unknown(4));
    }

    #[test]
    fn rejects_spans_cut_short() {
        let record = [&HEAD[..], &[0x02, 30]].concat();

        assert_eq!(
            decode_sleep(&record),
            Err(Error::PayloadTooShort {
                length: 42,
                needed: 46
            })
        );
    }

    #[test]
    fn lays_the_spans_end_to_end_from_falling_asleep() {
        let sleep = |start, end, stage| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        };

        assert_eq!(
            night().samples(INDIA),
            Ok(vec![
                sleep(1_795_888_800, 1_795_890_600, SleepStage::Light),
                sleep(1_795_890_600, 1_795_893_300, SleepStage::Deep),
                sleep(1_795_893_300, 1_795_893_600, SleepStage::Awake),
            ])
        );
    }

    #[test]
    fn skips_a_span_of_zero_minutes() {
        let mut night = night();
        night.spans[1].minutes = 0;

        assert_eq!(night.samples(INDIA).map(|samples| samples.len()), Ok(2));
    }

    #[test]
    fn rejects_a_night_before_1970() {
        let mut night = night();
        night.fell_asleep_at.year = 1969;

        assert_eq!(night.samples(INDIA), Err(InstantOutOfRange));
    }
}
