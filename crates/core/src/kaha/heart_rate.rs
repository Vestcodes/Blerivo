use super::Error;
use super::history::day_history_request;
use crate::readings::{BloodPressureSample, HeartRateSample};
use crate::time::MinuteOfDay;

const GET_HEART_RATE_HISTORY: u8 = 0x02;
const RECORD_LENGTH: usize = 4;
const DIASTOLIC_OFFSET: usize = 1;
const SYSTOLIC_OFFSET: usize = 2;
const SLOT_MINUTES: u16 = 5;
const NO_DATA: u8 = 0xFF;
const NO_PRESSURE: u8 = 0;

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
    Ok(slot_records(payload, start_hour)?
        .filter(|(_, record)| record[0] != NO_DATA)
        .map(|(starts_at, record)| HeartRateSample {
            starts_at,
            bpm: record[0],
        })
        .collect())
}

/// Blood pressure from the same reply; the vendor app maps FF to 0, so a zero is no reading either.
pub fn decode_blood_pressure_history(
    payload: &[u8],
    start_hour: u8,
) -> Result<Vec<BloodPressureSample>, Error> {
    Ok(slot_records(payload, start_hour)?
        .filter(|(_, record)| {
            record[DIASTOLIC_OFFSET] != NO_DATA && record[SYSTOLIC_OFFSET] != NO_DATA
        })
        .filter(|(_, record)| {
            record[DIASTOLIC_OFFSET] != NO_PRESSURE && record[SYSTOLIC_OFFSET] != NO_PRESSURE
        })
        .map(|(starts_at, record)| BloodPressureSample {
            starts_at,
            systolic_mmhg: u16::from(record[SYSTOLIC_OFFSET]),
            diastolic_mmhg: u16::from(record[DIASTOLIC_OFFSET]),
        })
        .collect())
}

fn slot_records(
    payload: &[u8],
    start_hour: u8,
) -> Result<impl Iterator<Item = (MinuteOfDay, &[u8; RECORD_LENGTH])>, Error> {
    if !payload.len().is_multiple_of(RECORD_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: RECORD_LENGTH,
        });
    }
    let first_minute = MinuteOfDay::at(u16::from(start_hour), 0).0;
    let (records, _) = payload.as_chunks::<RECORD_LENGTH>();
    Ok((first_minute..)
        .step_by(usize::from(SLOT_MINUTES))
        .map(MinuteOfDay)
        .zip(records))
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
    fn reads_blood_pressure_from_the_diastolic_then_systolic_bytes() {
        assert_eq!(
            decode_blood_pressure_history(&[72, 80, 120, 0], 8),
            Ok(vec![BloodPressureSample {
                starts_at: MinuteOfDay(480),
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            }])
        );
    }

    #[test]
    fn skips_a_slot_whose_blood_pressure_is_ff() {
        assert_eq!(
            decode_blood_pressure_history(&[72, 0xFF, 0xFF, 0], 8),
            Ok(vec![])
        );
    }

    #[test]
    fn skips_a_slot_whose_blood_pressure_is_zero() {
        assert_eq!(decode_blood_pressure_history(&[72, 0, 0, 0], 8), Ok(vec![]));
    }

    #[test]
    fn skips_a_slot_with_only_one_pressure_byte() {
        assert_eq!(
            decode_blood_pressure_history(&[72, 80, 0xFF, 0], 8),
            Ok(vec![])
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
