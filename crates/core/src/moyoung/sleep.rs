use super::{Error, encode_frame};

const SLEEP_TODAY_COMMAND: u8 = 0x32;
const RECORD_LENGTH: usize = 3;
const HOURS_PER_DAY: u16 = 24;
const MINUTES_PER_HOUR: u16 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepStage {
    Awake,
    Light,
    Deep,
    Rem,
    Unknown(u8),
}

impl From<u8> for SleepStage {
    fn from(code: u8) -> Self {
        match code {
            0 => SleepStage::Awake,
            1 => SleepStage::Light,
            2 => SleepStage::Deep,
            3 => SleepStage::Rem,
            other => SleepStage::Unknown(other),
        }
    }
}

/// Minutes since local midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MinuteOfDay(pub u16);

/// A stage that starts at `starts_at` and lasts until the next record's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepRecord {
    pub stage: SleepStage,
    pub starts_at: MinuteOfDay,
}

pub fn sleep_today_request() -> Vec<u8> {
    encode_frame(SLEEP_TODAY_COMMAND, &[]).expect("an empty payload always fits a frame")
}

pub fn decode_sleep_records(payload: &[u8]) -> Result<Vec<SleepRecord>, Error> {
    if !payload.len().is_multiple_of(RECORD_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: RECORD_LENGTH,
        });
    }
    let (records, _) = payload.as_chunks::<RECORD_LENGTH>();
    Ok(records.iter().map(sleep_record).collect())
}

/// The hour is taken modulo 24, as the vendor SDK does.
fn sleep_record([stage, hour, minute]: &[u8; RECORD_LENGTH]) -> SleepRecord {
    let hour = u16::from(*hour) % HOURS_PER_DAY;
    let minute = u16::from(*minute);
    SleepRecord {
        stage: SleepStage::from(*stage),
        starts_at: MinuteOfDay(hour * MINUTES_PER_HOUR + minute),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_last_nights_sleep_with_command_0x32() {
        assert_eq!(sleep_today_request(), vec![0xFE, 0xEA, 0x10, 0x05, 0x32]);
    }

    #[test]
    fn decodes_each_record_as_a_stage_and_its_start_minute() {
        let records = decode_sleep_records(&[0x01, 23, 10, 0x02, 1, 5]);

        assert_eq!(
            records,
            Ok(vec![
                SleepRecord {
                    stage: SleepStage::Light,
                    starts_at: MinuteOfDay(1_390)
                },
                SleepRecord {
                    stage: SleepStage::Deep,
                    starts_at: MinuteOfDay(65)
                },
            ])
        );
    }

    #[test]
    fn maps_every_documented_stage_code() {
        let stages: Vec<SleepStage> = (0..=3).map(SleepStage::from).collect();

        assert_eq!(
            stages,
            vec![
                SleepStage::Awake,
                SleepStage::Light,
                SleepStage::Deep,
                SleepStage::Rem
            ]
        );
    }

    #[test]
    fn keeps_an_undocumented_stage_code() {
        assert_eq!(SleepStage::from(7), SleepStage::Unknown(7));
    }

    #[test]
    fn wraps_hour_24_to_midnight() {
        let records = decode_sleep_records(&[0x00, 24, 30]);

        assert_eq!(
            records.map(|records| records[0].starts_at),
            Ok(MinuteOfDay(30))
        );
    }

    #[test]
    fn rejects_a_payload_that_is_not_whole_records() {
        assert_eq!(
            decode_sleep_records(&[0x01, 23]),
            Err(Error::InvalidRecordLength {
                length: 2,
                record_length: 3
            })
        );
    }
}
