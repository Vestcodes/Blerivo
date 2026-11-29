use super::Error;

const HEADER: u8 = 0x6F;
const TRAILER: u8 = 0x8F;
const HEADER_LENGTH: usize = 5;
const TRAILER_LENGTH: usize = 1;
const FRAME_OVERHEAD: usize = HEADER_LENGTH + TRAILER_LENGTH;

/// Written alone to 8002 after every complete command frame on 8001.
pub const END_OF_COMMAND: u8 = 0x03;

/// What the phone asks of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Get = 0x70,
    Set = 0x71,
}

/// A received frame; `action` is 80 for data and 81 for the general acknowledgement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub command: u8,
    pub action: u8,
    pub payload: Vec<u8>,
}

/// `6F [command] [action] [payload length u16 LE] [payload] 8F`.
pub fn encode_frame(command: u8, request: Request, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let length = u16::try_from(payload.len()).map_err(|_| Error::PayloadTooLong {
        length: payload.len(),
    })?;
    let mut frame = Vec::with_capacity(FRAME_OVERHEAD + payload.len());
    frame.extend_from_slice(&[HEADER, command, request as u8]);
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(payload);
    frame.push(TRAILER);
    Ok(frame)
}

pub fn decode_frame(bytes: &[u8]) -> Result<Frame, Error> {
    let expected = declared_length(bytes)?;
    if bytes.len() != expected {
        return Err(Error::LengthMismatch {
            declared: expected,
            actual: bytes.len(),
        });
    }
    if bytes.last() != Some(&TRAILER) {
        return Err(Error::MissingTrailer);
    }
    Ok(Frame {
        command: bytes[1],
        action: bytes[2],
        payload: bytes[HEADER_LENGTH..expected - TRAILER_LENGTH].to_vec(),
    })
}

fn declared_length(bytes: &[u8]) -> Result<usize, Error> {
    let [header, _, _, low, high, ..] = bytes else {
        return Err(Error::FrameTooShort {
            length: bytes.len(),
        });
    };
    if *header != HEADER {
        return Err(Error::MissingHeader);
    }
    Ok(usize::from(u16::from_le_bytes([*low, *high])) + FRAME_OVERHEAD)
}

/// Joins 8002 notifications until the declared length has arrived.
#[derive(Debug, Default)]
pub struct FrameAssembler {
    pending: Vec<u8>,
}

impl FrameAssembler {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Option<Frame>, Error> {
        self.pending.extend_from_slice(chunk);
        if self.pending.len() < HEADER_LENGTH {
            return Ok(None);
        }
        let expected = match declared_length(&self.pending) {
            Ok(expected) => expected,
            Err(error) => {
                self.pending.clear();
                return Err(error);
            }
        };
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
    fn encodes_the_documented_battery_request() {
        assert_eq!(
            encode_frame(0x08, Request::Get, &[0x00]),
            Ok(vec![0x6F, 0x08, 0x70, 0x01, 0x00, 0x00, 0x8F])
        );
    }

    #[test]
    fn encodes_a_set_request() {
        assert_eq!(
            encode_frame(0x93, Request::Set, &[0x01]),
            Ok(vec![0x6F, 0x93, 0x71, 0x01, 0x00, 0x01, 0x8F])
        );
    }

    #[test]
    fn rejects_a_payload_whose_length_overflows_the_field() {
        assert_eq!(
            encode_frame(0x08, Request::Set, &[0; 65_536]),
            Err(Error::PayloadTooLong { length: 65_536 })
        );
    }

    #[test]
    fn decodes_a_data_reply() {
        assert_eq!(
            decode_frame(&[0x6F, 0x08, 0x80, 0x01, 0x00, 0x5A, 0x8F]),
            Ok(Frame {
                command: 0x08,
                action: 0x80,
                payload: vec![0x5A]
            })
        );
    }

    #[test]
    fn rejects_a_frame_without_the_header() {
        assert_eq!(
            decode_frame(&[0x6E, 0x08, 0x80, 0x01, 0x00, 0x5A, 0x8F]),
            Err(Error::MissingHeader)
        );
    }

    #[test]
    fn rejects_a_frame_without_the_trailer() {
        assert_eq!(
            decode_frame(&[0x6F, 0x08, 0x80, 0x01, 0x00, 0x5A, 0x00]),
            Err(Error::MissingTrailer)
        );
    }

    #[test]
    fn rejects_a_frame_longer_than_it_declares() {
        assert_eq!(
            decode_frame(&[0x6F, 0x08, 0x80, 0x00, 0x00, 0x5A, 0x8F]),
            Err(Error::LengthMismatch {
                declared: 6,
                actual: 7
            })
        );
    }

    #[test]
    fn rejects_a_frame_shorter_than_its_header() {
        assert_eq!(
            decode_frame(&[0x6F, 0x08, 0x80, 0x01]),
            Err(Error::FrameTooShort { length: 4 })
        );
    }

    #[test]
    fn joins_a_reply_split_across_notifications() {
        let mut assembler = FrameAssembler::default();
        let first = assembler.push(&[0x6F, 0x08, 0x80]);
        let second = assembler.push(&[0x01, 0x00, 0x5A, 0x8F]);

        assert_eq!(
            (first, second),
            (
                Ok(None),
                Ok(Some(Frame {
                    command: 0x08,
                    action: 0x80,
                    payload: vec![0x5A]
                }))
            )
        );
    }

    #[test]
    fn starts_over_after_a_chunk_without_the_header() {
        let mut assembler = FrameAssembler::default();
        let stray = assembler.push(&[0x00, 0x08, 0x80, 0x01, 0x00]);
        let next = assembler.push(&[0x6F, 0x08, 0x80, 0x01, 0x00, 0x5A, 0x8F]);

        assert_eq!(
            (stray, next),
            (
                Err(Error::MissingHeader),
                Ok(Some(Frame {
                    command: 0x08,
                    action: 0x80,
                    payload: vec![0x5A]
                }))
            )
        );
    }
}
