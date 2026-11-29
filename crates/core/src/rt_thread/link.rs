use super::Error;
use crate::crc::crc16_modbus;

const HEAD: u8 = 0xFC;
const TAIL: u8 = 0xCF;
const RESERVED: u8 = 0x00;
const HEAD_LENGTH: usize = 5;
const CRC_LENGTH: usize = 2;
const TAIL_LENGTH: usize = 1;
const FRAME_OVERHEAD: usize = HEAD_LENGTH + CRC_LENGTH + TAIL_LENGTH;
const FRAME_ID_INDEX: usize = 3;

/// The phone writes a frame in slices of this many bytes (SPP MTU 999 less 5).
pub const SPP_WRITE_SIZE: usize = 994;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkFrame {
    pub frame_id: u8,
    pub payload: Vec<u8>,
}

/// `FC [length u16 BE] [frame id] 00 [payload] [CRC-16/MODBUS BE] CF`; the length counts the whole frame.
pub fn encode_link_frame(frame_id: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let length =
        u16::try_from(FRAME_OVERHEAD + payload.len()).map_err(|_| Error::PayloadTooLong {
            length: payload.len(),
        })?;
    let mut frame = vec![HEAD];
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(&[frame_id, RESERVED]);
    frame.extend_from_slice(payload);
    frame.extend_from_slice(&crc16_modbus(&frame[1..]).to_be_bytes());
    frame.push(TAIL);
    Ok(frame)
}

/// Cuts link frames out of the SPP byte stream; bytes before a frame head are skipped.
#[derive(Debug, Default)]
pub struct LinkAssembler {
    buffer: Vec<u8>,
}

impl LinkAssembler {
    /// Every frame completed by `bytes`; a frame with a bad tail or CRC is dropped and reported.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<LinkFrame, Error>> {
        self.buffer.extend_from_slice(bytes);
        let mut frames = Vec::new();
        while let Some(frame) = self.next_frame() {
            frames.push(frame);
        }
        frames
    }

    fn next_frame(&mut self) -> Option<Result<LinkFrame, Error>> {
        let start = self.buffer.iter().position(|byte| *byte == HEAD);
        self.buffer.drain(..start.unwrap_or(self.buffer.len()));
        let [_, high, low, ..] = self.buffer[..] else {
            return None;
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        if length < FRAME_OVERHEAD {
            self.buffer.remove(0);
            return Some(Err(Error::LengthBelowOverhead { length }));
        }
        if self.buffer.len() < length {
            return None;
        }
        let frame: Vec<u8> = self.buffer.drain(..length).collect();
        Some(check_frame(&frame))
    }
}

fn check_frame(frame: &[u8]) -> Result<LinkFrame, Error> {
    let tail_at = frame.len() - TAIL_LENGTH;
    if frame[tail_at] != TAIL {
        return Err(Error::MissingTail);
    }
    let crc_at = tail_at - CRC_LENGTH;
    let declared = u16::from_be_bytes([frame[crc_at], frame[crc_at + 1]]);
    let computed = crc16_modbus(&frame[1..crc_at]);
    if declared != computed {
        return Err(Error::ChecksumMismatch { declared, computed });
    }
    Ok(LinkFrame {
        frame_id: frame[FRAME_ID_INDEX],
        payload: frame[HEAD_LENGTH..crc_at].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK_UP: [u8; 29] = [
        0xFC, 0x00, 0x1D, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x10, 0x66, 0x66, 0x69, 0x00, 0x01,
        0x81, 0x08, 0x00, 0x5F, 0x6C, 0x69, 0x6E, 0x6B, 0x5F, 0x75, 0x70, 0xBE, 0x69, 0xCF,
    ];
    const WATCH_REPLY: [u8; 18] = [
        0xFC, 0x00, 0x12, 0x05, 0x00, 0x01, 0x01, 0x00, 0x07, 0x40, 0x04, 0x00, 0x00, 0x00, 0x00,
        0x4A, 0x4B, 0xCF,
    ];

    #[test]
    fn reproduces_the_documented_link_up_frame() {
        assert_eq!(
            encode_link_frame(0x01, &LINK_UP[5..26]),
            Ok(LINK_UP.to_vec())
        );
    }

    #[test]
    fn rejects_a_payload_whose_frame_overflows_the_length() {
        assert_eq!(
            encode_link_frame(0x01, &[0; 65_528]),
            Err(Error::PayloadTooLong { length: 65_528 })
        );
    }

    #[test]
    fn reads_the_documented_watch_reply() {
        assert_eq!(
            LinkAssembler::default().push(&WATCH_REPLY),
            vec![Ok(LinkFrame {
                frame_id: 0x05,
                payload: WATCH_REPLY[5..15].to_vec()
            })]
        );
    }

    #[test]
    fn joins_a_frame_split_across_reads_after_stray_bytes() {
        let mut assembler = LinkAssembler::default();
        let mut first = vec![0x00, 0x13];
        first.extend_from_slice(&WATCH_REPLY[..7]);
        let waiting = assembler.push(&first);
        let done = assembler.push(&WATCH_REPLY[7..]);

        assert_eq!((waiting.len(), done.len()), (0, 1));
    }

    #[test]
    fn reads_two_frames_from_one_read() {
        let mut stream = WATCH_REPLY.to_vec();
        stream.extend_from_slice(&WATCH_REPLY);

        assert_eq!(LinkAssembler::default().push(&stream).len(), 2);
    }

    #[test]
    fn drops_a_frame_with_a_bad_crc() {
        let mut corrupted = WATCH_REPLY;
        corrupted[10] = 0x05;

        assert_eq!(
            LinkAssembler::default().push(&corrupted),
            vec![Err(Error::ChecksumMismatch {
                declared: 0x4A4B,
                computed: 0x8A76
            })]
        );
    }

    #[test]
    fn drops_a_frame_without_its_tail() {
        let mut corrupted = WATCH_REPLY;
        corrupted[17] = 0x00;

        assert_eq!(
            LinkAssembler::default().push(&corrupted),
            vec![Err(Error::MissingTail)]
        );
    }

    #[test]
    fn skips_a_head_byte_whose_length_is_impossible() {
        let mut stream = vec![0xFC, 0x00, 0x02];
        stream.extend_from_slice(&WATCH_REPLY);

        assert_eq!(
            LinkAssembler::default().push(&stream),
            vec![
                Err(Error::LengthBelowOverhead { length: 2 }),
                Ok(LinkFrame {
                    frame_id: 0x05,
                    payload: WATCH_REPLY[5..15].to_vec()
                })
            ]
        );
    }
}
