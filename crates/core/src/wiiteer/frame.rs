use super::Error;

const LENGTH_BYTES: usize = 2;
const COMMAND_INDEX: usize = LENGTH_BYTES;
const PAYLOAD_START: usize = COMMAND_INDEX + 1;
const CRC_BYTES: usize = 2;
const CRC_POLYNOMIAL: u16 = 0x1021;
const CRC_INITIAL: u16 = 0xFFFF;
const CRC_TOP_BIT: u16 = 0x8000;
const BITS_PER_BYTE: u32 = 8;
const CRC_TABLE_SIZE: usize = 256;
const CRC_TABLE: [u16; CRC_TABLE_SIZE] = crc_table();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub command: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    /// Replies repeat the request's command byte.
    pub fn answers(&self, request: &[u8]) -> bool {
        decode_frame(request).is_ok_and(|request| request.command == self.command)
    }
}

/// `[length u16 BE][command][payload][CRC u16 BE]`; the length and CRC cover the command and payload.
pub fn encode_frame(command: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let mut body = Vec::with_capacity(1 + payload.len());
    body.push(command);
    body.extend_from_slice(payload);
    let length = u16::try_from(body.len()).map_err(|_| Error::PayloadTooLong {
        length: payload.len(),
    })?;
    let mut frame = length.to_be_bytes().to_vec();
    frame.extend_from_slice(&body);
    frame.extend_from_slice(&checksum(&body).to_be_bytes());
    Ok(frame)
}

/// Splits a received frame without checking its length or CRC, as the vendor app does.
pub fn decode_frame(bytes: &[u8]) -> Result<Frame, Error> {
    if bytes.len() < PAYLOAD_START + CRC_BYTES {
        return Err(Error::FrameTooShort {
            length: bytes.len(),
        });
    }
    Ok(Frame {
        command: bytes[COMMAND_INDEX],
        payload: bytes[PAYLOAD_START..bytes.len() - CRC_BYTES].to_vec(),
    })
}

/// The MSB-first CCITT table applied with an LSB-first update: not a catalogue CRC-16.
fn checksum(bytes: &[u8]) -> u16 {
    bytes.iter().fold(CRC_INITIAL, |crc, byte| {
        CRC_TABLE[usize::from(crc.to_le_bytes()[0] ^ byte)] ^ (crc >> BITS_PER_BYTE)
    })
}

const fn crc_table() -> [u16; CRC_TABLE_SIZE] {
    let mut table = [0; CRC_TABLE_SIZE];
    let mut index = 0;
    while index < CRC_TABLE_SIZE {
        let mut value = (index as u16) << BITS_PER_BYTE;
        let mut bit = 0;
        while bit < BITS_PER_BYTE {
            value = if value & CRC_TOP_BIT == 0 {
                value << 1
            } else {
                (value << 1) ^ CRC_POLYNOMIAL
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_documented_check_value() {
        assert_eq!(checksum(b"123456789"), 0x6EB4);
    }

    #[test]
    fn encodes_the_documented_battery_request() {
        assert_eq!(
            encode_frame(0x12, &[0x00]),
            Ok(vec![0x00, 0x02, 0x12, 0x00, 0xBF, 0x37])
        );
    }

    #[test]
    fn rejects_a_payload_whose_length_overflows_the_field() {
        assert_eq!(
            encode_frame(0x12, &[0; 65_535]),
            Err(Error::PayloadTooLong { length: 65_535 })
        );
    }

    #[test]
    fn decodes_a_frame_without_checking_its_length_or_crc() {
        assert_eq!(
            decode_frame(&[0x00, 0x09, 0x12, 0x55, 0xAA, 0xBB]),
            Ok(Frame {
                command: 0x12,
                payload: vec![0x55]
            })
        );
    }

    #[test]
    fn decodes_an_empty_payload() {
        assert_eq!(
            decode_frame(&[0x00, 0x01, 0x12, 0xAA, 0xBB]),
            Ok(Frame {
                command: 0x12,
                payload: vec![]
            })
        );
    }

    #[test]
    fn answers_a_request_with_the_same_command() {
        let time_ack = Frame {
            command: 0x10,
            payload: vec![0x00],
        };

        assert!(time_ack.answers(&[0x00, 0x09, 0x10, 0x01, 0x80, 0xDB, 0x0B, 0x6B, 0x55]));
    }

    #[test]
    fn does_not_answer_a_request_with_another_command() {
        let battery = Frame {
            command: 0x12,
            payload: vec![0x64],
        };

        assert!(!battery.answers(&[0x00, 0x02, 0x20, 0x00, 0xBD, 0x31]));
    }

    #[test]
    fn rejects_a_frame_without_room_for_the_crc() {
        assert_eq!(
            decode_frame(&[0x00, 0x01, 0x12, 0xAA]),
            Err(Error::FrameTooShort { length: 4 })
        );
    }
}
