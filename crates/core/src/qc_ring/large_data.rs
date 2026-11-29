use super::Error;

const HEADER: u8 = 0xBC;
const COMMAND_INDEX: usize = 1;
const HEADER_LENGTH: usize = 6;
const CRC_MODBUS_POLYNOMIAL: u16 = 0xA001;
const CRC_MODBUS_INITIAL: u16 = 0xFFFF;
/// boAt's payload for the sleep and SpO2 requests; that it asks for every stored day is a guess.
pub(super) const EVERY_STORED_DAY: u8 = 0xFF;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LargeDataFrame {
    pub command: u8,
    pub payload: Vec<u8>,
    pub checksum_matches: bool,
}

impl LargeDataFrame {
    /// Replies are matched to the pending request by command byte.
    pub fn answers(&self, request: &[u8]) -> bool {
        request.get(COMMAND_INDEX) == Some(&self.command)
    }
}

/// `[BC][command][payload length u16 LE][CRC-16/MODBUS of the payload u16 LE][payload]`.
pub fn encode_large_data_frame(command: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let length = u16::try_from(payload.len()).map_err(|_| Error::PayloadTooLong {
        length: payload.len(),
    })?;
    let mut frame = vec![HEADER, command];
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(&crc_modbus(payload).to_le_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

/// The vendor SDK never checks the CRC on receive, so a mismatch is reported rather than rejected.
pub fn decode_large_data_frame(bytes: &[u8]) -> Result<LargeDataFrame, Error> {
    let declared = declared_length(bytes)?;
    if bytes.len() != declared {
        return Err(Error::LengthMismatch {
            declared,
            actual: bytes.len(),
        });
    }
    let payload = &bytes[HEADER_LENGTH..];
    let declared_crc = u16::from_le_bytes([bytes[4], bytes[5]]);
    Ok(LargeDataFrame {
        command: bytes[COMMAND_INDEX],
        payload: payload.to_vec(),
        checksum_matches: declared_crc == crc_modbus(payload),
    })
}

fn declared_length(bytes: &[u8]) -> Result<usize, Error> {
    if bytes.first() != Some(&HEADER) {
        return Err(Error::MissingHeader);
    }
    if bytes.len() < HEADER_LENGTH {
        return Err(Error::FrameTooShort {
            length: bytes.len(),
        });
    }
    Ok(HEADER_LENGTH + usize::from(u16::from_le_bytes([bytes[2], bytes[3]])))
}

/// CRC-16/MODBUS: reflected polynomial 0x8005, initial value FFFF, no final XOR.
fn crc_modbus(bytes: &[u8]) -> u16 {
    bytes.iter().fold(CRC_MODBUS_INITIAL, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte), |crc, _| {
            if crc & 1 == 1 {
                (crc >> 1) ^ CRC_MODBUS_POLYNOMIAL
            } else {
                crc >> 1
            }
        })
    })
}

/// Joins large-data notifications: a frame starts with BC and ends once its declared payload has arrived.
#[derive(Debug, Default)]
pub struct LargeDataAssembler {
    pending: Vec<u8>,
}

impl LargeDataAssembler {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Option<LargeDataFrame>, Error> {
        if self.pending.is_empty() && chunk.first() != Some(&HEADER) {
            return Err(Error::ContinuationWithoutStart);
        }
        self.pending.extend_from_slice(chunk);
        if self.pending.len() < HEADER_LENGTH
            || self.pending.len() < declared_length(&self.pending)?
        {
            return Ok(None);
        }
        let frame = decode_large_data_frame(&self.pending);
        self.pending.clear();
        frame.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEVEN_DAY_TEMPERATURE_REQUEST: [u8; 7] = [0xBC, 0x25, 0x01, 0x00, 0xFE, 0x82, 0x07];

    #[test]
    fn computes_the_crc_16_modbus_check_value() {
        assert_eq!(crc_modbus(b"123456789"), 0x4B37);
    }

    #[test]
    fn builds_the_documented_temperature_request() {
        assert_eq!(
            encode_large_data_frame(0x25, &[0x07]),
            Ok(SEVEN_DAY_TEMPERATURE_REQUEST.to_vec())
        );
    }

    #[test]
    fn sends_an_empty_payload_with_length_zero_and_crc_ffff() {
        assert_eq!(
            encode_large_data_frame(0x27, &[]),
            Ok(vec![0xBC, 0x27, 0x00, 0x00, 0xFF, 0xFF])
        );
    }

    #[test]
    fn rejects_a_payload_that_overflows_the_length_field() {
        assert_eq!(
            encode_large_data_frame(0x27, &vec![0; 65_536]),
            Err(Error::PayloadTooLong { length: 65_536 })
        );
    }

    #[test]
    fn decodes_the_command_and_payload_and_confirms_the_crc() {
        assert_eq!(
            decode_large_data_frame(&SEVEN_DAY_TEMPERATURE_REQUEST),
            Ok(LargeDataFrame {
                command: 0x25,
                payload: vec![0x07],
                checksum_matches: true
            })
        );
    }

    #[test]
    fn answers_a_request_with_the_same_command_byte_after_the_header() {
        let reply = decode_large_data_frame(&SEVEN_DAY_TEMPERATURE_REQUEST).unwrap();

        assert!(reply.answers(&[0xBC, 0x25]));
    }

    #[test]
    fn reports_a_crc_mismatch_without_rejecting_the_frame() {
        let mut corrupted = SEVEN_DAY_TEMPERATURE_REQUEST;
        corrupted[6] = 0x08;

        assert_eq!(
            decode_large_data_frame(&corrupted).map(|frame| frame.checksum_matches),
            Ok(false)
        );
    }

    #[test]
    fn rejects_bytes_without_the_bc_header() {
        assert_eq!(
            decode_large_data_frame(&SEVEN_DAY_TEMPERATURE_REQUEST[1..]),
            Err(Error::MissingHeader)
        );
    }

    #[test]
    fn rejects_bytes_shorter_than_the_header() {
        assert_eq!(
            decode_large_data_frame(&SEVEN_DAY_TEMPERATURE_REQUEST[..5]),
            Err(Error::FrameTooShort { length: 5 })
        );
    }

    #[test]
    fn rejects_a_frame_shorter_than_its_declared_length() {
        assert_eq!(
            decode_large_data_frame(&SEVEN_DAY_TEMPERATURE_REQUEST[..6]),
            Err(Error::LengthMismatch {
                declared: 7,
                actual: 6
            })
        );
    }

    #[test]
    fn assembles_a_frame_split_inside_its_header() {
        let mut assembler = LargeDataAssembler::default();
        let first = assembler.push(&SEVEN_DAY_TEMPERATURE_REQUEST[..3]);
        let second = assembler.push(&SEVEN_DAY_TEMPERATURE_REQUEST[3..]);

        assert_eq!(
            (first, second.map(|frame| frame.map(|frame| frame.payload))),
            (Ok(None), Ok(Some(vec![0x07])))
        );
    }

    #[test]
    fn rejects_a_continuation_before_any_frame_start() {
        let mut assembler = LargeDataAssembler::default();

        assert_eq!(
            assembler.push(&[0x07]),
            Err(Error::ContinuationWithoutStart)
        );
    }

    #[test]
    fn rejects_chunks_that_run_past_the_declared_length_and_starts_over() {
        let mut assembler = LargeDataAssembler::default();
        let mut overrun = SEVEN_DAY_TEMPERATURE_REQUEST.to_vec();
        overrun.push(0x00);
        let rejected = assembler.push(&overrun);
        let next = assembler.push(&SEVEN_DAY_TEMPERATURE_REQUEST);

        assert_eq!(
            (rejected, next.map(|frame| frame.is_some())),
            (
                Err(Error::LengthMismatch {
                    declared: 7,
                    actual: 8
                }),
                Ok(true)
            )
        );
    }
}
