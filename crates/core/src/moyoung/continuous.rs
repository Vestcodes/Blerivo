use super::{Error, encode_frame};

const CONTINUOUS_MEASURE_COMMAND: u8 = 0x7E;
const MEASURE_STATE_COMMAND: u8 = 0x8E;
const ON: u8 = 1;
const OFF: u8 = 0;
const VITAL_STATE_LENGTH: usize = 2;

/// A vital the watch can measure around the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinuousVital {
    BloodPressure = 1,
    Spo2 = 2,
    Temperature = 3,
}

impl TryFrom<u8> for ContinuousVital {
    type Error = Error;

    fn try_from(code: u8) -> Result<Self, Error> {
        match code {
            1 => Ok(ContinuousVital::BloodPressure),
            2 => Ok(ContinuousVital::Spo2),
            3 => Ok(ContinuousVital::Temperature),
            code => Err(Error::UnknownVital { code }),
        }
    }
}

/// A 0x8E reply: one byte is the scheduled SpO2 interval code, two bytes a vital's continuous state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeasureState {
    TimingSpo2Interval(u8),
    Continuous { vital: ContinuousVital, on: bool },
}

pub fn continuous_measuring_on_command(vital: ContinuousVital) -> Vec<u8> {
    vital_command(CONTINUOUS_MEASURE_COMMAND, &[vital as u8, ON])
}

pub fn continuous_measuring_off_command(vital: ContinuousVital) -> Vec<u8> {
    vital_command(CONTINUOUS_MEASURE_COMMAND, &[vital as u8, OFF])
}

pub fn continuous_measuring_state_request(vital: ContinuousVital) -> Vec<u8> {
    vital_command(MEASURE_STATE_COMMAND, &[vital as u8])
}

fn vital_command(command: u8, payload: &[u8]) -> Vec<u8> {
    encode_frame(command, payload).expect("a vital payload always fits a frame")
}

pub fn decode_measure_state(payload: &[u8]) -> Result<MeasureState, Error> {
    match *payload {
        [interval_code] => Ok(MeasureState::TimingSpo2Interval(interval_code)),
        [vital, state] => Ok(MeasureState::Continuous {
            vital: ContinuousVital::try_from(vital)?,
            on: state == ON,
        }),
        _ => Err(Error::UnexpectedPayloadLength {
            length: payload.len(),
            expected: VITAL_STATE_LENGTH,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_continuous_spo2_on() {
        assert_eq!(
            continuous_measuring_on_command(ContinuousVital::Spo2),
            vec![0xFE, 0xEA, 0x10, 0x07, 0x7E, 0x02, 0x01]
        );
    }

    #[test]
    fn switches_continuous_temperature_off() {
        assert_eq!(
            continuous_measuring_off_command(ContinuousVital::Temperature),
            vec![0xFE, 0xEA, 0x10, 0x07, 0x7E, 0x03, 0x00]
        );
    }

    #[test]
    fn asks_the_continuous_state_of_blood_pressure() {
        assert_eq!(
            continuous_measuring_state_request(ContinuousVital::BloodPressure),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x8E, 0x01]
        );
    }

    #[test]
    fn reads_one_byte_as_the_scheduled_spo2_interval() {
        assert_eq!(
            decode_measure_state(&[0x06]),
            Ok(MeasureState::TimingSpo2Interval(6))
        );
    }

    #[test]
    fn reads_two_bytes_as_a_vital_and_its_state() {
        assert_eq!(
            decode_measure_state(&[0x02, 0x01]),
            Ok(MeasureState::Continuous {
                vital: ContinuousVital::Spo2,
                on: true
            })
        );
    }

    #[test]
    fn reads_any_state_but_1_as_off() {
        assert_eq!(
            decode_measure_state(&[0x01, 0x00]),
            Ok(MeasureState::Continuous {
                vital: ContinuousVital::BloodPressure,
                on: false
            })
        );
    }

    #[test]
    fn maps_vital_code_3_to_temperature() {
        assert_eq!(
            ContinuousVital::try_from(3),
            Ok(ContinuousVital::Temperature)
        );
    }

    #[test]
    fn rejects_an_undocumented_vital() {
        assert_eq!(
            decode_measure_state(&[0x04, 0x01]),
            Err(Error::UnknownVital { code: 4 })
        );
    }

    #[test]
    fn rejects_a_reply_of_neither_form() {
        assert_eq!(
            decode_measure_state(&[]),
            Err(Error::UnexpectedPayloadLength {
                length: 0,
                expected: 2
            })
        );
    }
}
