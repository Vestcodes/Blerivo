use super::{Error, encode_frame};

const SPO2_COMMAND: u8 = 0x6B;
const START_MEASUREMENT: u8 = 0x00;
const STOP_MEASUREMENT: u8 = 0xFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Reading {
    pub percent: u8,
}

pub fn spo2_measurement_start() -> Vec<u8> {
    spo2_command(START_MEASUREMENT)
}

pub fn spo2_measurement_stop() -> Vec<u8> {
    spo2_command(STOP_MEASUREMENT)
}

fn spo2_command(action: u8) -> Vec<u8> {
    encode_frame(SPO2_COMMAND, &[action]).expect("a one-byte payload always fits a frame")
}

pub fn decode_spo2_result(payload: &[u8]) -> Result<Spo2Reading, Error> {
    let &percent = payload.first().ok_or(Error::EmptyPayload)?;
    Ok(Spo2Reading { percent })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_a_measurement_with_action_00() {
        assert_eq!(
            spo2_measurement_start(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x6B, 0x00]
        );
    }

    #[test]
    fn stops_a_measurement_with_action_ff() {
        assert_eq!(
            spo2_measurement_stop(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x6B, 0xFF]
        );
    }

    #[test]
    fn decodes_the_percentage_from_the_first_byte() {
        assert_eq!(decode_spo2_result(&[97]), Ok(Spo2Reading { percent: 97 }));
    }

    #[test]
    fn rejects_an_empty_result() {
        assert_eq!(decode_spo2_result(&[]), Err(Error::EmptyPayload));
    }
}
