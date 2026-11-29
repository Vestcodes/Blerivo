use super::Error;
use crate::crc::crc16_arc;

const HEADER: u8 = 0xAB;
const HEADER_LENGTH: usize = 9;
const CHECKSUMMED_FROM: usize = 6;
const COMMAND_OFFSET: usize = 6;
const LENGTH_OVERHEAD: usize = 6;
const KEY_BYTES: usize = 3;
const REQUEST_FLAGS: u8 = 0x01;
const ACK_FLAGS: u8 = 0x11;
const REPLY_BIT: u8 = 0x10;
const NACK_BIT: u8 = 0x20;

/// What the frame does with its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFlag {
    Update = 0x00,
    Read = 0x10,
    ReadContinue = 0x11,
    Create = 0x20,
    Delete = 0x30,
    Reset = 0x40,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub command: u8,
    pub key: u8,
    pub key_flag: u8,
    pub is_reply: bool,
    pub is_nack: bool,
    pub payload: Vec<u8>,
}

impl Frame {
    /// A reply repeats the command, key and key flag of the request it answers.
    pub fn answers(&self, request: &[u8]) -> bool {
        let key = [self.command, self.key, self.key_flag];
        self.is_reply && request.get(COMMAND_OFFSET..HEADER_LENGTH) == Some(key.as_slice())
    }
}

/// `[AB][flags][length u16 BE][CRC-16/ARC u16 BE][command][key][key flag][payload]`.
pub fn request_frame(
    command: u8,
    key: u8,
    key_flag: KeyFlag,
    payload: &[u8],
) -> Result<Vec<u8>, Error> {
    build_frame(REQUEST_FLAGS, command, key, key_flag as u8, payload)
}

/// The empty answer to a frame the watch sent on its own, echoing its command, key and flag.
pub fn ack_frame(command: u8, key: u8, key_flag: u8) -> Vec<u8> {
    build_frame(ACK_FLAGS, command, key, key_flag, &[])
        .expect("an empty payload always fits a frame")
}

fn build_frame(
    flags: u8,
    command: u8,
    key: u8,
    key_flag: u8,
    payload: &[u8],
) -> Result<Vec<u8>, Error> {
    let length = u16::try_from(KEY_BYTES + payload.len()).map_err(|_| Error::PayloadTooLong {
        length: payload.len(),
    })?;
    let mut body = vec![command, key, key_flag];
    body.extend_from_slice(payload);
    let mut frame = vec![HEADER, flags];
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(&crc16_arc(&body).to_be_bytes());
    frame.extend_from_slice(&body);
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
    let declared = u16::from_be_bytes([bytes[4], bytes[5]]);
    let computed = crc16_arc(&bytes[CHECKSUMMED_FROM..]);
    if declared != computed {
        return Err(Error::ChecksumMismatch { declared, computed });
    }
    Ok(Frame {
        command: bytes[6],
        key: bytes[7],
        key_flag: bytes[8],
        is_reply: bytes[1] & REPLY_BIT != 0,
        is_nack: bytes[1] & NACK_BIT != 0,
        payload: bytes[HEADER_LENGTH..].to_vec(),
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
    Ok(usize::from(u16::from_be_bytes([bytes[2], bytes[3]])) + LENGTH_OVERHEAD)
}

/// Joins notification chunks: a frame starts on a chunk beginning AB and takes every chunk until its declared length.
#[derive(Debug, Default)]
pub struct FrameAssembler {
    pending: Vec<u8>,
}

impl FrameAssembler {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Option<Frame>, Error> {
        if self.pending.is_empty() && chunk.first() != Some(&HEADER) {
            return Err(Error::ContinuationWithoutStart);
        }
        self.pending.extend_from_slice(chunk);
        if self.pending.len() < HEADER_LENGTH {
            return Ok(None);
        }
        if self.pending.len() < declared_length(&self.pending)? {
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

    const BATTERY_READ: [u8; 9] = [0xAB, 0x01, 0x00, 0x03, 0xFC, 0xA0, 0x02, 0x03, 0x10];

    #[test]
    fn builds_the_documented_battery_read_request() {
        assert_eq!(
            request_frame(0x02, 0x03, KeyFlag::Read, &[]),
            Ok(BATTERY_READ.to_vec())
        );
    }

    #[test]
    fn builds_the_documented_heart_rate_delete_request() {
        assert_eq!(
            request_frame(0x05, 0x03, KeyFlag::Delete, &[]),
            Ok(vec![0xAB, 0x01, 0x00, 0x03, 0xE5, 0x10, 0x05, 0x03, 0x30])
        );
    }

    #[test]
    fn acknowledges_a_watch_push_with_an_empty_reply_frame() {
        assert_eq!(ack_frame(0x02, 0x03, 0x00)[..2], [0xAB, 0x11]);
    }

    #[test]
    fn decodes_a_reply_with_its_payload() {
        let mut reply = request_frame(0x02, 0x03, KeyFlag::Read, &[0x55]).unwrap();
        reply[1] = 0x11;

        assert_eq!(
            decode_frame(&reply),
            Ok(Frame {
                command: 0x02,
                key: 0x03,
                key_flag: 0x10,
                is_reply: true,
                is_nack: false,
                payload: vec![0x55],
            })
        );
    }

    #[test]
    fn flags_a_negative_acknowledgement() {
        let mut nack = BATTERY_READ;
        nack[1] = 0x31;

        assert_eq!(decode_frame(&nack).map(|frame| frame.is_nack), Ok(true));
    }

    #[test]
    fn rejects_a_frame_with_a_corrupted_checksum() {
        let mut corrupted = BATTERY_READ;
        corrupted[8] = 0x30;

        assert_eq!(
            decode_frame(&corrupted),
            Err(Error::ChecksumMismatch {
                declared: 0xFCA0,
                computed: 0x24A1
            })
        );
    }

    #[test]
    fn rejects_bytes_without_the_ab_header() {
        assert_eq!(decode_frame(&BATTERY_READ[1..]), Err(Error::MissingHeader));
    }

    #[test]
    fn rejects_bytes_shorter_than_the_header() {
        assert_eq!(
            decode_frame(&BATTERY_READ[..8]),
            Err(Error::FrameTooShort { length: 8 })
        );
    }

    #[test]
    fn rejects_a_frame_longer_than_declared() {
        let mut longer = BATTERY_READ.to_vec();
        longer.push(0x00);

        assert_eq!(
            decode_frame(&longer),
            Err(Error::LengthMismatch {
                declared: 9,
                actual: 10
            })
        );
    }

    #[test]
    fn assembles_a_frame_split_across_notifications() {
        let mut assembler = FrameAssembler::default();
        let first = assembler.push(&BATTERY_READ[..5]);
        let second = assembler.push(&BATTERY_READ[5..]);

        assert_eq!(
            (first, second.map(|frame| frame.map(|frame| frame.key))),
            (Ok(None), Ok(Some(0x03)))
        );
    }

    #[test]
    fn keeps_joining_when_a_continuation_starts_with_ab() {
        let frame = request_frame(0x05, 0x03, KeyFlag::Read, &[0xAB, 0x01]).unwrap();
        let mut assembler = FrameAssembler::default();
        let _ = assembler.push(&frame[..HEADER_LENGTH]);

        assert_eq!(
            assembler
                .push(&frame[HEADER_LENGTH..])
                .map(|frame| frame.map(|frame| frame.payload)),
            Ok(Some(vec![0xAB, 0x01]))
        );
    }

    #[test]
    fn rejects_a_continuation_before_any_frame_start() {
        let mut assembler = FrameAssembler::default();

        assert_eq!(
            assembler.push(&BATTERY_READ[5..]),
            Err(Error::ContinuationWithoutStart)
        );
    }

    #[test]
    fn answers_the_request_it_repeats() {
        let mut reply = BATTERY_READ;
        reply[1] = 0x11;

        assert!(decode_frame(&reply).unwrap().answers(&BATTERY_READ));
    }

    #[test]
    fn does_not_take_a_push_for_an_answer() {
        assert!(!decode_frame(&BATTERY_READ).unwrap().answers(&BATTERY_READ));
    }

    #[test]
    fn tells_a_delete_reply_from_a_read_reply() {
        let mut delete_reply = request_frame(0x02, 0x03, KeyFlag::Delete, &[]).unwrap();
        delete_reply[1] = 0x11;

        assert!(!decode_frame(&delete_reply).unwrap().answers(&BATTERY_READ));
    }

    #[test]
    fn tells_replies_to_different_keys_apart() {
        let mut version_reply = request_frame(0x02, 0x04, KeyFlag::Read, &[]).unwrap();
        version_reply[1] = 0x11;

        assert!(!decode_frame(&version_reply).unwrap().answers(&BATTERY_READ));
    }
}
