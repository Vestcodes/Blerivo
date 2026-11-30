use super::parts::{DayPart, decode_fixed_width_part, part_request};
use super::{Error, encode_frame};

pub(super) const BLOOD_PRESSURE_COMMAND: u8 = 0x69;
const BLOOD_PRESSURE_RING_COMMAND: u8 = 0x3D;
const START: [u8; 3] = [0x00, 0x00, 0x00];
const STOP: [u8; 3] = [0xFF, 0xFF, 0xFF];
const RESULT_LENGTH: usize = 3;
const LAST_RING_PART_INDEX: u8 = 19;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BloodPressureReading {
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
}

pub fn blood_pressure_start() -> Vec<u8> {
    blood_pressure_command(&START)
}

pub fn blood_pressure_stop() -> Vec<u8> {
    blood_pressure_command(&STOP)
}

fn blood_pressure_command(action: &[u8]) -> Vec<u8> {
    encode_frame(BLOOD_PRESSURE_COMMAND, action).expect("a three-byte payload always fits a frame")
}

/// Accepted only as exactly three bytes: one the vendor SDK does not read, systolic, diastolic.
pub fn decode_blood_pressure_result(payload: &[u8]) -> Result<BloodPressureReading, Error> {
    let [_unread, systolic_mmhg, diastolic_mmhg] = *payload else {
        return Err(Error::UnexpectedPayloadLength {
            length: payload.len(),
            expected: RESULT_LENGTH,
        });
    };
    Ok(BloodPressureReading {
        systolic_mmhg,
        diastolic_mmhg,
    })
}

/// Part 0 to 19 of the last 24 hours of 1-minute blood pressure; the vendor app never asks for it.
pub fn blood_pressure_ring_request(index: u8) -> Result<Vec<u8>, Error> {
    part_request(BLOOD_PRESSURE_RING_COMMAND, index, LAST_RING_PART_INDEX)
}

/// Systolic and diastolic per minute slot, kept as sent: the facts give no marker for a missing reading.
pub fn decode_blood_pressure_ring(payload: &[u8]) -> Result<DayPart<BloodPressureReading>, Error> {
    decode_fixed_width_part(payload, |[systolic_mmhg, diastolic_mmhg]| {
        BloodPressureReading {
            systolic_mmhg,
            diastolic_mmhg,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_documented_blood_pressure_start() {
        assert_eq!(
            blood_pressure_start(),
            vec![0xFE, 0xEA, 0x10, 0x08, 0x69, 0x00, 0x00, 0x00]
        );
    }

    #[test]
    fn stops_blood_pressure_with_ff_ff_ff() {
        assert_eq!(
            blood_pressure_stop(),
            vec![0xFE, 0xEA, 0x10, 0x08, 0x69, 0xFF, 0xFF, 0xFF]
        );
    }

    #[test]
    fn reads_systolic_and_diastolic_after_the_unread_byte() {
        assert_eq!(
            decode_blood_pressure_result(&[0x00, 118, 77]),
            Ok(BloodPressureReading {
                systolic_mmhg: 118,
                diastolic_mmhg: 77
            })
        );
    }

    #[test]
    fn rejects_a_result_of_any_other_length() {
        assert_eq!(
            decode_blood_pressure_result(&[0x00, 118, 77, 0x00]),
            Err(Error::UnexpectedPayloadLength {
                length: 4,
                expected: 3
            })
        );
    }

    #[test]
    fn requests_a_ring_part_with_command_0x3d() {
        assert_eq!(
            blood_pressure_ring_request(19),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x3D, 0x13])
        );
    }

    #[test]
    fn reads_ring_slots_as_systolic_diastolic_pairs() {
        assert_eq!(
            decode_blood_pressure_ring(&[0x05, 118, 77, 0, 0]),
            Ok(DayPart {
                index: 5,
                values: vec![
                    BloodPressureReading {
                        systolic_mmhg: 118,
                        diastolic_mmhg: 77
                    },
                    BloodPressureReading {
                        systolic_mmhg: 0,
                        diastolic_mmhg: 0
                    },
                ]
            })
        );
    }
}
