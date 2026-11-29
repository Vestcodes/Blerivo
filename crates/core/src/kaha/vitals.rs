use super::history::{FITNESS_CLASS, day_history_request, u8_slots, u16_slots, validate_day_range};
use super::{Error, encode_frame};
use crate::readings::{SkinTemperatureSample, Spo2Sample};
use crate::time::MinuteOfDay;

const GET_SKIN_TEMPERATURE_HISTORY: u8 = 0x05;
const GET_SPO2_HISTORY: u8 = 0x26;
const GET_STRESS_HISTORY: u8 = 0xAA;
const READ_MODE: u8 = 0x40;
const STRESS_RECORD_LENGTH: usize = 5;
const STRESS_SLOT_MINUTES: u16 = 15;
const NO_DATA: u16 = 0xFFFF;

/// One 15-minute stress record; HRV and stress are in hundredths of an undocumented unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressRecord {
    pub starts_at: MinuteOfDay,
    pub record_type: u8,
    pub hrv_hundredths: Option<u16>,
    pub stress_hundredths: Option<u16>,
}

/// Automatic SpO2, one byte per 5-minute slot.
pub fn spo2_history_request(
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    day_history_request(GET_SPO2_HISTORY, day_offset, start_hour, end_hour)
}

pub fn decode_spo2_history(payload: &[u8], start_hour: u8) -> Vec<Spo2Sample> {
    u8_slots(payload, start_hour)
        .into_iter()
        .map(|(starts_at, percent)| Spo2Sample { starts_at, percent })
        .collect()
}

/// Skin temperature in tenths of a degree Celsius, one u16 per 5-minute slot.
pub fn skin_temperature_history_request(
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    day_history_request(
        GET_SKIN_TEMPERATURE_HISTORY,
        day_offset,
        start_hour,
        end_hour,
    )
}

pub fn decode_skin_temperature_history(
    payload: &[u8],
    start_hour: u8,
) -> Result<Vec<SkinTemperatureSample>, Error> {
    Ok(u16_slots(payload, start_hour)?
        .into_iter()
        .map(|(starts_at, deci_celsius)| SkinTemperatureSample {
            starts_at,
            deci_celsius,
        })
        .collect())
}

/// Stress and HRV in 15-minute slots; the request carries a read-mode byte before the day range.
pub fn stress_history_request(
    day_offset: u8,
    start_hour: u8,
    end_hour: u8,
) -> Result<Vec<u8>, Error> {
    validate_day_range(day_offset, start_hour, end_hour)?;
    encode_frame(
        FITNESS_CLASS,
        GET_STRESS_HISTORY,
        &[READ_MODE, day_offset, start_hour, end_hour],
    )
}

/// Byte 0 echoes the read mode; then 5-byte records: type, HRV (u16 LE), stress (u16 LE), FF FF meaning none.
pub fn decode_stress_history(payload: &[u8], start_hour: u8) -> Result<Vec<StressRecord>, Error> {
    let (_, records) = payload.split_first().ok_or(Error::PayloadTooShort {
        length: 0,
        minimum: 1,
    })?;
    if !records.len().is_multiple_of(STRESS_RECORD_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: records.len(),
            record_length: STRESS_RECORD_LENGTH,
        });
    }
    let first_minute = MinuteOfDay::at(u16::from(start_hour), 0).0;
    let (records, _) = records.as_chunks::<STRESS_RECORD_LENGTH>();
    Ok((first_minute..)
        .step_by(usize::from(STRESS_SLOT_MINUTES))
        .zip(records)
        .map(
            |(minute, [record_type, hrv_low, hrv_high, stress_low, stress_high])| StressRecord {
                starts_at: MinuteOfDay(minute),
                record_type: *record_type,
                hrv_hundredths: optional(u16::from_le_bytes([*hrv_low, *hrv_high])),
                stress_hundredths: optional(u16::from_le_bytes([*stress_low, *stress_high])),
            },
        )
        .collect())
}

fn optional(value: u16) -> Option<u16> {
    (value != NO_DATA).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_a_days_spo2_with_class_01_command_26() {
        assert_eq!(
            spo2_history_request(0, 8, 23),
            Ok(vec![0x01, 0x26, 0x07, 0x00, 0x00, 0x08, 0x17])
        );
    }

    #[test]
    fn places_spo2_slots_five_minutes_apart_and_skips_empty_ones() {
        assert_eq!(
            decode_spo2_history(&[97, 0xFF, 95], 8),
            vec![
                Spo2Sample {
                    starts_at: MinuteOfDay(480),
                    percent: 97
                },
                Spo2Sample {
                    starts_at: MinuteOfDay(490),
                    percent: 95
                },
            ]
        );
    }

    #[test]
    fn requests_a_days_skin_temperature_with_command_05() {
        assert_eq!(
            skin_temperature_history_request(1, 0, 23),
            Ok(vec![0x01, 0x05, 0x07, 0x00, 0x01, 0x00, 0x17])
        );
    }

    #[test]
    fn decodes_skin_temperature_in_tenths_of_a_degree() {
        assert_eq!(
            decode_skin_temperature_history(&[0x56, 0x01, 0xFF, 0xFF], 8),
            Ok(vec![SkinTemperatureSample {
                starts_at: MinuteOfDay(480),
                deci_celsius: 342
            }])
        );
    }

    #[test]
    fn requests_stress_with_the_read_mode_before_the_day_range() {
        assert_eq!(
            stress_history_request(0, 8, 23),
            Ok(vec![0x01, 0xAA, 0x08, 0x00, 0x40, 0x00, 0x08, 0x17])
        );
    }

    #[test]
    fn rejects_a_stress_request_outside_the_kept_week() {
        assert_eq!(
            stress_history_request(7, 0, 23),
            Err(Error::InvalidDayOffset { day_offset: 7 })
        );
    }

    #[test]
    fn decodes_stress_records_fifteen_minutes_apart_after_the_echoed_mode() {
        let payload = [
            0x40, 0x01, 0x34, 0x12, 0xB8, 0x0B, 0x03, 0xFF, 0xFF, 0xFF, 0xFF,
        ];

        assert_eq!(
            decode_stress_history(&payload, 8),
            Ok(vec![
                StressRecord {
                    starts_at: MinuteOfDay(480),
                    record_type: 1,
                    hrv_hundredths: Some(0x1234),
                    stress_hundredths: Some(3_000)
                },
                StressRecord {
                    starts_at: MinuteOfDay(495),
                    record_type: 3,
                    hrv_hundredths: None,
                    stress_hundredths: None
                },
            ])
        );
    }

    #[test]
    fn rejects_stress_records_that_split_a_record() {
        assert_eq!(
            decode_stress_history(&[0x40, 0x01, 0x34], 8),
            Err(Error::InvalidRecordLength {
                length: 2,
                record_length: 5
            })
        );
    }

    #[test]
    fn rejects_an_empty_stress_payload() {
        assert_eq!(
            decode_stress_history(&[], 8),
            Err(Error::PayloadTooShort {
                length: 0,
                minimum: 1
            })
        );
    }
}
