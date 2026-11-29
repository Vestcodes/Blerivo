use super::Error;
use super::history::day_history_request;
use crate::readings::HeartRateSample;
use crate::time::MinuteOfDay;

const GET_HEART_RATE_HISTORY: u8 = 0x02;
const RECORD_LENGTH: usize = 4;
const SLOT_MINUTES: u16 = 5;
const NO_DATA: u8 = 0xFF;

/// Heart rate (and, on some watches, blood pressure) per 5-minute slot for one day.
pub fn heart_rate_history_request(
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    day_history_request(GET_HEART_RATE_HISTORY, day_offset, start_hour, end_hour)
}

/// 4-byte records from `start_hour`: heart rate, diastolic, systolic, then an undocumented byte; FF is no data.
pub fn decode_heart_rate_history(
    payload: &[u8],
    start_hour: u8,
) -> Result<Vec<HeartRateSample>, Error> {
    if !payload.len().is_multiple_of(RECORD_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: RECORD_LENGTH,
        });
    }
    let first_minute = MinuteOfDay::at(u16::from(start_hour), 0).0;
    let (records, _) = payload.as_chunks::<RECORD_LENGTH>();
    Ok(records
        .iter()
        .zip((first_minute..).step_by(usize::from(SLOT_MINUTES)))
        .filter(|(record, _)| record[0] != NO_DATA)
        .map(|(record, minute)| HeartRateSample {
            starts_at: MinuteOfDay(minute),
            bpm: record[0],
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_a_days_heart_rate_with_class_01_command_02() {
        assert_eq!(
            heart_rate_history_request(0, 8, 23),
            Ok(vec![0x01, 0x02, 0x07, 0x00, 0x00, 0x08, 0x17])
        );
    }

    #[test]
    fn places_each_record_five_minutes_apart_and_skips_slots_without_data() {
        let payload = [72, 0xFF, 0xFF, 0, 0xFF, 0xFF, 0xFF, 0, 80, 0xFF, 0xFF, 0];

        assert_eq!(
            decode_heart_rate_history(&payload, 8),
            Ok(vec![
                HeartRateSample {
                    starts_at: MinuteOfDay(480),
                    bpm: 72
                },
                HeartRateSample {
                    starts_at: MinuteOfDay(490),
                    bpm: 80
                },
            ])
        );
    }

    #[test]
    fn rejects_a_payload_that_splits_a_record() {
        assert_eq!(
            decode_heart_rate_history(&[72, 0xFF, 0xFF], 8),
            Err(Error::InvalidRecordLength {
                length: 3,
                record_length: 4
            })
        );
    }
}
