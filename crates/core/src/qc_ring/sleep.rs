use super::large_data::EVERY_STORED_DAY;
use super::{Error, encode_large_data_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SleepStage};
use crate::time::{LocalDay, MinuteOfDay, UnixSeconds};

const GET_SLEEP: u8 = 0x27;
const NIGHT_COUNT_LENGTH: usize = 1;
const RECORD_PREFIX_LENGTH: usize = 2;
const SLEEP_TIMES_LENGTH: usize = 4;
const STAGE_PAIR_LENGTH: usize = 2;
const LAST_WAKE_DAY_START: MinuteOfDay = MinuteOfDay(1_080);
const SECONDS_PER_MINUTE: u32 = 60;
const SECONDS_PER_DAY: u32 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSpan {
    /// `None` for codes 00 and 01, which mark no data.
    pub stage: Option<SleepStage>,
    pub minutes: u8,
}

/// One night, its spans laid end to end from `starts_at`; a start after 18:00 falls on the day before waking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepRecord {
    /// Days from the wake day back to today.
    pub day_offset: u8,
    pub starts_at: MinuteOfDay,
    pub ends_at: MinuteOfDay,
    pub spans: Vec<SleepSpan>,
}

impl SleepRecord {
    /// Anchors on `wake_day`, today minus `day_offset`; no-data spans give no sample but keep their minutes.
    pub fn samples(&self, wake_day: LocalDay) -> Result<Vec<Sample>, InstantOutOfRange> {
        let mut start = self.start_instant(wake_day)?;
        let mut samples = Vec::with_capacity(self.spans.len());
        for span in &self.spans {
            let end = start
                .0
                .checked_add(u32::from(span.minutes) * SECONDS_PER_MINUTE)
                .map(UnixSeconds)
                .ok_or(InstantOutOfRange)?;
            if let Some(stage) = span.stage {
                samples.push(Sample {
                    start,
                    end,
                    measurement: Measurement::Sleep(stage),
                });
            }
            start = end;
        }
        Ok(samples)
    }

    fn start_instant(&self, wake_day: LocalDay) -> Result<UnixSeconds, InstantOutOfRange> {
        let on_wake_day = wake_day
            .instant(u32::from(self.starts_at.0))
            .ok_or(InstantOutOfRange)?;
        if self.starts_at <= LAST_WAKE_DAY_START {
            return Ok(on_wake_day);
        }
        on_wake_day
            .0
            .checked_sub(SECONDS_PER_DAY)
            .map(UnixSeconds)
            .ok_or(InstantOutOfRange)
    }
}

pub fn sleep_request() -> Vec<u8> {
    encode_large_data_frame(GET_SLEEP, &[EVERY_STORED_DAY])
        .expect("a one-byte payload always fits a frame")
}

/// Byte 0 counts the nights; each record spans its length byte plus two.
pub fn decode_sleep(payload: &[u8]) -> Result<Vec<SleepRecord>, Error> {
    let (&night_count, mut rest) = payload.split_first().ok_or(Error::PayloadTooShort {
        length: 0,
        minimum: NIGHT_COUNT_LENGTH,
    })?;
    let mut records = Vec::with_capacity(usize::from(night_count));
    for _ in 0..night_count {
        let (record, after) = split_record(rest)?;
        records.push(decode_record(record)?);
        rest = after;
    }
    Ok(records)
}

fn split_record(bytes: &[u8]) -> Result<(&[u8], &[u8]), Error> {
    let [_, record_length, ..] = bytes else {
        return Err(Error::PayloadTooShort {
            length: bytes.len(),
            minimum: RECORD_PREFIX_LENGTH,
        });
    };
    let length = usize::from(*record_length) + RECORD_PREFIX_LENGTH;
    bytes
        .split_at_checked(length)
        .ok_or(Error::PayloadTooShort {
            length: bytes.len(),
            minimum: length,
        })
}

/// Day offset, length, start and end minutes (u16 LE), then (stage, minutes) pairs.
fn decode_record(record: &[u8]) -> Result<SleepRecord, Error> {
    let [day_offset, _, start_0, start_1, end_0, end_1, pairs @ ..] = record else {
        return Err(Error::PayloadTooShort {
            length: record.len(),
            minimum: RECORD_PREFIX_LENGTH + SLEEP_TIMES_LENGTH,
        });
    };
    if !pairs.len().is_multiple_of(STAGE_PAIR_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: pairs.len(),
            record_length: STAGE_PAIR_LENGTH,
        });
    }
    let (pairs, _) = pairs.as_chunks::<STAGE_PAIR_LENGTH>();
    Ok(SleepRecord {
        day_offset: *day_offset,
        starts_at: MinuteOfDay(u16::from_le_bytes([*start_0, *start_1])),
        ends_at: MinuteOfDay(u16::from_le_bytes([*end_0, *end_1])),
        spans: pairs
            .iter()
            .map(|&[code, minutes]| SleepSpan {
                stage: stage(code),
                minutes,
            })
            .collect(),
    })
}

fn stage(code: u8) -> Option<SleepStage> {
    match code {
        0x00 | 0x01 => None,
        0x02 => Some(SleepStage::Light),
        0x03 => Some(SleepStage::Deep),
        0x04 => Some(SleepStage::Rem),
        0x05 => Some(SleepStage::Awake),
        other => Some(SleepStage::Unknown(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, UtcOffset};

    const NOVEMBER_29_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        offset: UtcOffset { minutes: 330 },
    };

    fn night(starts_at: u16, spans: Vec<SleepSpan>) -> SleepRecord {
        SleepRecord {
            day_offset: 0,
            starts_at: MinuteOfDay(starts_at),
            ends_at: MinuteOfDay(420),
            spans,
        }
    }

    fn span(stage: Option<SleepStage>, minutes: u8) -> SleepSpan {
        SleepSpan { stage, minutes }
    }

    #[test]
    fn builds_the_documented_request() {
        assert_eq!(
            sleep_request(),
            vec![0xBC, 0x27, 0x01, 0x00, 0xFF, 0x00, 0xFF]
        );
    }

    #[test]
    fn decodes_a_night_and_maps_every_stage_code() {
        let payload = [
            1, 1, 18, 0x64, 0x05, 0xA4, 0x01, 0x02, 60, 0x03, 90, 0x00, 10, 0x01, 2, 0x04, 30,
            0x05, 5, 0x09, 1,
        ];

        assert_eq!(
            decode_sleep(&payload),
            Ok(vec![SleepRecord {
                day_offset: 1,
                starts_at: MinuteOfDay(1_380),
                ends_at: MinuteOfDay(420),
                spans: vec![
                    span(Some(SleepStage::Light), 60),
                    span(Some(SleepStage::Deep), 90),
                    span(None, 10),
                    span(None, 2),
                    span(Some(SleepStage::Rem), 30),
                    span(Some(SleepStage::Awake), 5),
                    span(Some(SleepStage::Unknown(9)), 1),
                ],
            }])
        );
    }

    #[test]
    fn starts_each_record_two_bytes_past_its_length() {
        let payload = [2, 0, 4, 0, 0, 0, 0, 1, 4, 0, 0, 0, 0];
        let records = decode_sleep(&payload).unwrap();

        assert_eq!(
            records
                .iter()
                .map(|record| record.day_offset)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
    }

    #[test]
    fn rejects_an_empty_payload() {
        assert_eq!(
            decode_sleep(&[]),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    #[test]
    fn rejects_a_night_count_without_a_record() {
        assert_eq!(
            decode_sleep(&[1, 0]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn rejects_a_record_cut_short_of_its_length() {
        assert_eq!(
            decode_sleep(&[1, 0, 10, 0, 0, 0, 0]),
            Err(Error::PayloadTooShort {
                length: 6,
                minimum: 12
            })
        );
    }

    #[test]
    fn rejects_a_record_too_short_for_its_sleep_times() {
        assert_eq!(
            decode_sleep(&[1, 0, 2, 0, 0]),
            Err(Error::PayloadTooShort {
                length: 4,
                minimum: 6
            })
        );
    }

    #[test]
    fn rejects_a_record_that_splits_a_stage_pair() {
        assert_eq!(
            decode_sleep(&[1, 0, 5, 0, 0, 0, 0, 0x02]),
            Err(Error::InvalidRecordLength {
                length: 1,
                record_length: 2
            })
        );
    }

    #[test]
    fn starts_after_18_00_on_the_evening_before_and_skips_no_data_spans() {
        let record = night(
            1_380,
            vec![
                span(Some(SleepStage::Light), 60),
                span(None, 10),
                span(Some(SleepStage::Deep), 30),
            ],
        );

        assert_eq!(
            record.samples(NOVEMBER_29_2026_IN_INDIA),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_887_000),
                    end: UnixSeconds(1_795_890_600),
                    measurement: Measurement::Sleep(SleepStage::Light),
                },
                Sample {
                    start: UnixSeconds(1_795_891_200),
                    end: UnixSeconds(1_795_893_000),
                    measurement: Measurement::Sleep(SleepStage::Deep),
                },
            ])
        );
    }

    #[test]
    fn keeps_a_start_at_exactly_18_00_on_the_wake_day() {
        let record = night(1_080, vec![span(Some(SleepStage::Light), 1)]);
        let samples = record.samples(NOVEMBER_29_2026_IN_INDIA).unwrap();

        assert_eq!(samples[0].start, UnixSeconds(1_795_955_400));
    }

    #[test]
    fn rejects_an_evening_start_before_1970() {
        let epoch_day = LocalDay {
            date: LocalDate {
                year: 1970,
                month: 1,
                day: 1,
            },
            offset: UtcOffset { minutes: 0 },
        };
        let record = night(1_380, vec![span(Some(SleepStage::Light), 1)]);

        assert_eq!(record.samples(epoch_day), Err(InstantOutOfRange));
    }
}
