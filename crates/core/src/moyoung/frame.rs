use super::Error;

const HEADER: [u8; 2] = [0xFE, 0xEA];
const HEADER_LENGTH: usize = 5;
const FLAG_BEFORE_MTU_EXCHANGE: u8 = 0x10;
const FLAG_AFTER_MTU_EXCHANGE: u8 = 0x20;
const FLAG_INDEX: usize = 2;
const LENGTH_INDEX: usize = 3;
const COMMAND_INDEX: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub command: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    /// A query's reply repeats its command and payload bytes (index, day, kind) before its own values.
    pub fn answers(&self, query: &[u8]) -> bool {
        decode_frame(query).is_ok_and(|query| {
            query.command == self.command && self.payload.starts_with(&query.payload)
        })
    }
}

pub fn encode_frame(command: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let total_length = HEADER_LENGTH + payload.len();
    let length_byte = u8::try_from(total_length).map_err(|_| Error::PayloadTooLong {
        length: payload.len(),
    })?;
    let mut frame = Vec::with_capacity(total_length);
    frame.extend_from_slice(&HEADER);
    frame.extend_from_slice(&[FLAG_BEFORE_MTU_EXCHANGE, length_byte, command]);
    frame.extend_from_slice(payload);
    Ok(frame)
}

pub fn decode_frame(bytes: &[u8]) -> Result<Frame, Error> {
    let expected = declared_length(bytes)?;
    if bytes.len() < expected {
        return Err(Error::TruncatedFrame {
            expected,
            actual: bytes.len(),
        });
    }
    if bytes.len() > expected {
        return Err(Error::OversizedFrame {
            expected,
            actual: bytes.len(),
        });
    }
    Ok(Frame {
        command: bytes[COMMAND_INDEX],
        payload: bytes[HEADER_LENGTH..].to_vec(),
    })
}

/// The vendor app flags its frames 0x20 once writes are no longer cut into 20-byte chunks.
pub fn mark_after_mtu_exchange(mut frame: Vec<u8>) -> Vec<u8> {
    if let Some(flag) = frame.get_mut(FLAG_INDEX) {
        *flag = FLAG_AFTER_MTU_EXCHANGE;
    }
    frame
}

/// The flag byte lends bit 0 as length bit 8 once the watch leaves the pre-MTU flag.
fn declared_length(bytes: &[u8]) -> Result<usize, Error> {
    if bytes.len() < HEADER_LENGTH || bytes[..HEADER.len()] != HEADER {
        return Err(Error::MissingHeader);
    }
    let flag = bytes[FLAG_INDEX];
    let high_bit = if flag == FLAG_BEFORE_MTU_EXCHANGE {
        0
    } else {
        usize::from(flag & 1)
    };
    Ok((high_bit << 8) | usize::from(bytes[LENGTH_INDEX]))
}

/// Joins notification chunks into frames: a frame starts with FE EA and ends at its declared length.
#[derive(Debug, Default)]
pub struct FrameAssembler {
    pending: Vec<u8>,
}

impl FrameAssembler {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Option<Frame>, Error> {
        if chunk.starts_with(&HEADER) {
            self.pending.clear();
        } else if self.pending.is_empty() {
            return Err(Error::ContinuationWithoutStart);
        }
        self.pending.extend_from_slice(chunk);
        if self.pending.len() < HEADER_LENGTH {
            return Ok(None);
        }
        let expected = declared_length(&self.pending)?;
        if self.pending.len() < expected {
            return Ok(None);
        }
        let frame = decode_frame(&self.pending);
        self.pending.clear();
        frame.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_a_command_with_the_pre_mtu_flag_and_total_length() {
        assert_eq!(
            encode_frame(0x33, &[0x01]),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x33, 0x01])
        );
    }

    #[test]
    fn rejects_a_payload_that_overflows_the_length_byte() {
        assert_eq!(
            encode_frame(0x33, &[0; 251]),
            Err(Error::PayloadTooLong { length: 251 })
        );
    }

    #[test]
    fn decodes_the_command_and_payload_of_a_complete_frame() {
        let frame = decode_frame(&[0xFE, 0xEA, 0x10, 0x07, 0x33, 0x01, 0x02]);

        assert_eq!(
            frame,
            Ok(Frame {
                command: 0x33,
                payload: vec![0x01, 0x02]
            })
        );
    }

    #[test]
    fn reads_bit_zero_of_a_post_mtu_flag_as_length_bit_eight() {
        let mut bytes = vec![0xFE, 0xEA, 0x21, 0x00, 0x51];
        bytes.resize(256, 0xAB);

        assert_eq!(
            decode_frame(&bytes).map(|frame| frame.payload.len()),
            Ok(251)
        );
    }

    #[test]
    fn answers_a_query_whose_command_and_payload_it_repeats() {
        let reply = Frame {
            command: 0xB6,
            payload: vec![0x01, 0x02, 0x51, 0x15],
        };

        assert!(reply.answers(&[0xFE, 0xEA, 0x10, 0x07, 0xB6, 0x01, 0x02]));
    }

    #[test]
    fn does_not_answer_a_query_for_another_day() {
        let reply = Frame {
            command: 0xB6,
            payload: vec![0x01, 0x02, 0x51, 0x15],
        };

        assert!(!reply.answers(&[0xFE, 0xEA, 0x10, 0x07, 0xB6, 0x01, 0x03]));
    }

    #[test]
    fn does_not_answer_a_query_with_another_command() {
        let reply = Frame {
            command: 0x33,
            payload: vec![0x01],
        };

        assert!(!reply.answers(&[0xFE, 0xEA, 0x10, 0x06, 0x59, 0x01]));
    }

    #[test]
    fn flags_a_frame_0x20_after_the_mtu_exchange() {
        let frame = mark_after_mtu_exchange(vec![0xFE, 0xEA, 0x10, 0x06, 0x5A, 0x00]);

        assert_eq!(frame, vec![0xFE, 0xEA, 0x20, 0x06, 0x5A, 0x00]);
    }

    #[test]
    fn rejects_bytes_without_the_fe_ea_header() {
        assert_eq!(
            decode_frame(&[0xFE, 0xEB, 0x10, 0x05, 0x33]),
            Err(Error::MissingHeader)
        );
    }

    #[test]
    fn rejects_a_frame_shorter_than_its_declared_length() {
        let frame = decode_frame(&[0xFE, 0xEA, 0x10, 0x07, 0x33, 0x01]);

        assert_eq!(
            frame,
            Err(Error::TruncatedFrame {
                expected: 7,
                actual: 6
            })
        );
    }

    #[test]
    fn rejects_a_frame_longer_than_its_declared_length() {
        let frame = decode_frame(&[0xFE, 0xEA, 0x10, 0x05, 0x33, 0x01]);

        assert_eq!(
            frame,
            Err(Error::OversizedFrame {
                expected: 5,
                actual: 6
            })
        );
    }

    #[test]
    fn assembles_a_frame_split_across_notification_chunks() {
        let mut assembler = FrameAssembler::default();
        let first = assembler.push(&[0xFE, 0xEA, 0x10, 0x08, 0x33, 0x01]);
        let second = assembler.push(&[0x02, 0x03]);

        assert_eq!(
            (first, second),
            (
                Ok(None),
                Ok(Some(Frame {
                    command: 0x33,
                    payload: vec![1, 2, 3]
                }))
            )
        );
    }

    #[test]
    fn rejects_a_continuation_chunk_before_any_frame_start() {
        let mut assembler = FrameAssembler::default();

        assert_eq!(
            assembler.push(&[0x02, 0x03]),
            Err(Error::ContinuationWithoutStart)
        );
    }

    #[test]
    fn restarts_when_a_new_header_arrives_mid_frame() {
        let mut assembler = FrameAssembler::default();
        let _ = assembler.push(&[0xFE, 0xEA, 0x10, 0x09, 0x33]);
        let restarted = assembler.push(&[0xFE, 0xEA, 0x10, 0x06, 0x34, 0x07]);

        assert_eq!(
            restarted,
            Ok(Some(Frame {
                command: 0x34,
                payload: vec![0x07]
            }))
        );
    }
}
