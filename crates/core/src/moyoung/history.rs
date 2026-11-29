use std::ops::RangeInclusive;

use super::heart_rate::decode_timed_heart_rate;
use super::parts::DayPart;
use super::sleep::{SleepRecord, decode_packed_sleep_records, decode_sleep_records};
use super::steps::{ActivityTotals, decode_slotted_totals, decode_today_activity};
use super::{Error, encode_frame};

const LEGACY_HISTORY_COMMAND: u8 = 0x33;
const HISTORY_COMMAND: u8 = 0xB6;
const STEPS: u8 = 0x00;
const SLEEP: u8 = 0x01;
const TIMED_HEART_RATE: u8 = 0x02;
const LEGACY_STEP_DAYS: RangeInclusive<u8> = 0..=2;
const LEGACY_SLEEP_DAYS: RangeInclusive<u8> = 1..=2;
const LEGACY_SLEEP_CODE_OFFSET: u8 = 2;
const HISTORY_DAYS: RangeInclusive<u8> = 0..=6;
const LAST_HEART_RATE_PART_INDEX: u8 = 3;
const HISTORY_HEADER_LENGTH: usize = 2;

/// A 0x33 reply: the totals of day 0 to 2, or the sleep of yesterday or the day before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyHistory {
    Steps {
        days_ago: u8,
        totals: ActivityTotals,
    },
    Sleep {
        days_ago: u8,
        records: Vec<SleepRecord>,
    },
}

/// A 0xB6 reply for one of the last seven days; four heart-rate parts make a day of 5-minute slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum History {
    Steps {
        days_ago: u8,
        totals: ActivityTotals,
    },
    Sleep {
        days_ago: u8,
        records: Vec<SleepRecord>,
    },
    TimedHeartRate {
        days_ago: u8,
        part: DayPart<Option<u8>>,
    },
}

pub fn legacy_steps_request(days_ago: u8) -> Result<Vec<u8>, Error> {
    require_day(days_ago, LEGACY_STEP_DAYS)?;
    encode_frame(LEGACY_HISTORY_COMMAND, &[days_ago])
}

/// The night that ended `days_ago` days back; the vendor app also asks yesterday's for last night.
pub fn legacy_sleep_request(days_ago: u8) -> Result<Vec<u8>, Error> {
    require_day(days_ago, LEGACY_SLEEP_DAYS)?;
    encode_frame(
        LEGACY_HISTORY_COMMAND,
        &[days_ago + LEGACY_SLEEP_CODE_OFFSET],
    )
}

pub fn decode_legacy_history(payload: &[u8]) -> Result<LegacyHistory, Error> {
    let (&day, values) = payload.split_first().ok_or(Error::EmptyPayload)?;
    if LEGACY_STEP_DAYS.contains(&day) {
        return Ok(LegacyHistory::Steps {
            days_ago: day,
            totals: decode_today_activity(values)?,
        });
    }
    let days_ago = day
        .checked_sub(LEGACY_SLEEP_CODE_OFFSET)
        .filter(|days_ago| LEGACY_SLEEP_DAYS.contains(days_ago))
        .ok_or(Error::InvalidDay { day })?;
    Ok(LegacyHistory::Sleep {
        days_ago,
        records: decode_sleep_records(values)?,
    })
}

pub fn history_steps_request(days_ago: u8) -> Result<Vec<u8>, Error> {
    history_request(STEPS, days_ago, &[])
}

pub fn history_sleep_request(days_ago: u8) -> Result<Vec<u8>, Error> {
    history_request(SLEEP, days_ago, &[])
}

/// Part `index` (0 to 3) of a day's scheduled 5-minute heart rates.
pub fn history_heart_rate_request(days_ago: u8, index: u8) -> Result<Vec<u8>, Error> {
    if index > LAST_HEART_RATE_PART_INDEX {
        return Err(Error::InvalidPartIndex { index });
    }
    history_request(TIMED_HEART_RATE, days_ago, &[index])
}

fn history_request(subcommand: u8, days_ago: u8, part: &[u8]) -> Result<Vec<u8>, Error> {
    require_day(days_ago, HISTORY_DAYS)?;
    let mut payload = vec![subcommand, days_ago];
    payload.extend_from_slice(part);
    encode_frame(HISTORY_COMMAND, &payload)
}

fn require_day(days_ago: u8, valid: RangeInclusive<u8>) -> Result<(), Error> {
    if valid.contains(&days_ago) {
        Ok(())
    } else {
        Err(Error::InvalidDay { day: days_ago })
    }
}

pub fn decode_history(payload: &[u8]) -> Result<History, Error> {
    let [subcommand, days_ago, values @ ..] = payload else {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum: HISTORY_HEADER_LENGTH,
        });
    };
    let days_ago = *days_ago;
    match *subcommand {
        STEPS => Ok(History::Steps {
            days_ago,
            totals: decode_slotted_totals(values)?,
        }),
        SLEEP => Ok(History::Sleep {
            days_ago,
            records: decode_packed_sleep_records(values)?,
        }),
        TIMED_HEART_RATE => Ok(History::TimedHeartRate {
            days_ago,
            part: decode_timed_heart_rate(values)?,
        }),
        subcommand => Err(Error::UnexpectedSubcommand { subcommand }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::SleepStage;
    use crate::time::MinuteOfDay;

    #[test]
    fn requests_the_totals_of_the_day_before_yesterday() {
        assert_eq!(
            legacy_steps_request(2),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x33, 0x02])
        );
    }

    #[test]
    fn rejects_legacy_totals_older_than_two_days() {
        assert_eq!(legacy_steps_request(3), Err(Error::InvalidDay { day: 3 }));
    }

    #[test]
    fn requests_yesterdays_sleep_with_code_3() {
        assert_eq!(
            legacy_sleep_request(1),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x33, 0x03])
        );
    }

    #[test]
    fn rejects_legacy_sleep_for_last_night() {
        assert_eq!(legacy_sleep_request(0), Err(Error::InvalidDay { day: 0 }));
    }

    #[test]
    fn rejects_legacy_sleep_older_than_two_days() {
        assert_eq!(legacy_sleep_request(3), Err(Error::InvalidDay { day: 3 }));
    }

    #[test]
    fn reads_legacy_totals_after_the_day_byte() {
        let payload = [0x01, 0x10, 0x27, 0x00, 0xE8, 0x03, 0x00, 0x32, 0x00, 0x00];

        assert_eq!(
            decode_legacy_history(&payload),
            Ok(LegacyHistory::Steps {
                days_ago: 1,
                totals: ActivityTotals {
                    steps: 10_000,
                    distance_metres: 1_000,
                    calories_kcal: 50,
                    active_time: None
                }
            })
        );
    }

    #[test]
    fn reads_legacy_sleep_of_day_code_4_as_two_days_ago() {
        assert_eq!(
            decode_legacy_history(&[0x04, 0x01, 23, 10]),
            Ok(LegacyHistory::Sleep {
                days_ago: 2,
                records: vec![SleepRecord {
                    stage: SleepStage::Light,
                    starts_at: MinuteOfDay(1_390)
                }]
            })
        );
    }

    #[test]
    fn rejects_an_undocumented_legacy_day_code() {
        assert_eq!(
            decode_legacy_history(&[0x05, 0x01, 23, 10]),
            Err(Error::InvalidDay { day: 5 })
        );
    }

    #[test]
    fn rejects_an_empty_legacy_reply() {
        assert_eq!(decode_legacy_history(&[]), Err(Error::EmptyPayload));
    }

    #[test]
    fn requests_the_totals_of_six_days_ago() {
        assert_eq!(
            history_steps_request(6),
            Ok(vec![0xFE, 0xEA, 0x10, 0x07, 0xB6, 0x00, 0x06])
        );
    }

    #[test]
    fn rejects_history_older_than_six_days() {
        assert_eq!(history_sleep_request(7), Err(Error::InvalidDay { day: 7 }));
    }

    #[test]
    fn requests_last_nights_sleep_with_subcommand_1() {
        assert_eq!(
            history_sleep_request(0),
            Ok(vec![0xFE, 0xEA, 0x10, 0x07, 0xB6, 0x01, 0x00])
        );
    }

    #[test]
    fn requests_a_heart_rate_part_of_an_earlier_day() {
        assert_eq!(
            history_heart_rate_request(6, 3),
            Ok(vec![0xFE, 0xEA, 0x10, 0x08, 0xB6, 0x02, 0x06, 0x03])
        );
    }

    #[test]
    fn rejects_a_heart_rate_part_beyond_the_fourth() {
        assert_eq!(
            history_heart_rate_request(0, 4),
            Err(Error::InvalidPartIndex { index: 4 })
        );
    }

    #[test]
    fn reads_slotted_totals_of_a_history_day() {
        let payload = [
            0x00, 0x01, 0x39, 0x30, 0x00, 0xAA, 0x3D, 0x22, 0x00, 0xBB, 0xB0, 0x01, 0x00, 0xCC,
        ];

        assert_eq!(
            decode_history(&payload),
            Ok(History::Steps {
                days_ago: 1,
                totals: ActivityTotals {
                    steps: 12_345,
                    distance_metres: 8_765,
                    calories_kcal: 432,
                    active_time: None
                }
            })
        );
    }

    #[test]
    fn reads_packed_sleep_of_a_history_day() {
        assert_eq!(
            decode_history(&[0x01, 0x00, 0x72, 0x29]),
            Ok(History::Sleep {
                days_ago: 0,
                records: vec![SleepRecord {
                    stage: SleepStage::Deep,
                    starts_at: MinuteOfDay(1_390)
                }]
            })
        );
    }

    #[test]
    fn reads_a_heart_rate_part_of_a_history_day() {
        assert_eq!(
            decode_history(&[0x02, 0x03, 0x01, 72, 30]),
            Ok(History::TimedHeartRate {
                days_ago: 3,
                part: DayPart {
                    index: 1,
                    values: vec![Some(72), None]
                }
            })
        );
    }

    #[test]
    fn rejects_an_undocumented_history_subcommand() {
        assert_eq!(
            decode_history(&[0x03, 0x00]),
            Err(Error::UnexpectedSubcommand { subcommand: 3 })
        );
    }

    #[test]
    fn rejects_a_history_reply_without_its_day() {
        assert_eq!(
            decode_history(&[0x00]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 2
            })
        );
    }
}
