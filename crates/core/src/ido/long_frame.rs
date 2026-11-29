//! The long (v3) frame IDO and TouchGui share, carried in BLE writes and notifications that each start with `33`.

use std::fmt;

const CHUNK_PREFIX: u8 = 0x33;
const CHUNK_PREFIX_LENGTH: usize = 1;
const MAGIC: [u8; 4] = [0xDA, 0xAD, 0xDA, 0xAD];
const VERSION: u8 = 0x01;
const VERSION_OFFSET: usize = 4;
const LENGTH_OFFSET: usize = 5;
const COMMAND_OFFSET: usize = 7;
const SEQUENCE_OFFSET: usize = 9;
const HEADER_LENGTH: usize = 11;
const CHECKSUM_LENGTH: usize = 2;
const CRC_CCITT_POLYNOMIAL: u16 = 0x1021;
const CRC_CCITT_INITIAL: u16 = 0xFFFF;
const CRC_TOP_BIT: u16 = 0x8000;
const BITS_PER_BYTE: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LongFrameError {
    PayloadTooLong { length: usize },
    WriteTooShort { write_length: usize },
    MissingChunkPrefix,
    MissingMagic,
    UnsupportedVersion { version: u8 },
    FrameTooShort { length: usize },
    DeclaredLengthBelowHeader { declared: usize },
    LengthMismatch { declared: usize, actual: usize },
    ContinuationWithoutStart,
}

impl fmt::Display for LongFrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LongFrameError::PayloadTooLong { length } => {
                write!(
                    formatter,
                    "payload of {length} bytes does not fit a long frame"
                )
            }
            LongFrameError::WriteTooShort { write_length } => write!(
                formatter,
                "a {write_length}-byte write cannot carry the 33 prefix and frame bytes"
            ),
            LongFrameError::MissingChunkPrefix => write!(formatter, "chunk does not start with 33"),
            LongFrameError::MissingMagic => {
                write!(formatter, "long frame does not start with da ad da ad")
            }
            LongFrameError::UnsupportedVersion { version } => {
                write!(formatter, "long frame version {version} is not 1")
            }
            LongFrameError::FrameTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a long frame")
            }
            LongFrameError::DeclaredLengthBelowHeader { declared } => write!(
                formatter,
                "long frame declares {declared} bytes, fewer than its 11-byte header"
            ),
            LongFrameError::LengthMismatch { declared, actual } => write!(
                formatter,
                "long frame declares {declared} bytes but has {actual}"
            ),
            LongFrameError::ContinuationWithoutStart => {
                write!(formatter, "chunk arrived before a long frame start")
            }
        }
    }
}

impl std::error::Error for LongFrameError {}

/// A reply carries the command and sequence of its request; the IDO app counts sequences from 2 and skips 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LongFrame {
    pub command: u16,
    pub sequence: u16,
    pub payload: Vec<u8>,
}

impl LongFrame {
    /// The length field counts header and payload, not the CRC, which is stored low byte first.
    pub fn encode(&self) -> Result<Vec<u8>, LongFrameError> {
        let length = u16::try_from(HEADER_LENGTH + self.payload.len()).map_err(|_| {
            LongFrameError::PayloadTooLong {
                length: self.payload.len(),
            }
        })?;
        let mut frame = MAGIC.to_vec();
        frame.push(VERSION);
        frame.extend_from_slice(&length.to_le_bytes());
        frame.extend_from_slice(&self.command.to_le_bytes());
        frame.extend_from_slice(&self.sequence.to_le_bytes());
        frame.extend_from_slice(&self.payload);
        frame.extend_from_slice(&crc_ccitt_false(&frame).to_le_bytes());
        Ok(frame)
    }

    /// The BLE writes for this frame: each is `33` and up to `write_length - 1` frame bytes.
    pub fn writes(&self, write_length: usize) -> Result<Vec<Vec<u8>>, LongFrameError> {
        let frame_bytes_per_write = write_length
            .checked_sub(CHUNK_PREFIX_LENGTH)
            .filter(|&bytes| bytes > 0)
            .ok_or(LongFrameError::WriteTooShort { write_length })?;
        Ok(self
            .encode()?
            .chunks(frame_bytes_per_write)
            .map(|chunk| [&[CHUNK_PREFIX], chunk].concat())
            .collect())
    }
}

pub fn is_long_frame_chunk(notification: &[u8]) -> bool {
    notification.first() == Some(&CHUNK_PREFIX)
}

/// Decodes a whole frame without its `33` prefixes; the IDO app does not check a received CRC, so neither does this.
pub fn decode_long_frame(bytes: &[u8]) -> Result<LongFrame, LongFrameError> {
    let expected = declared_frame_length(bytes)?;
    if bytes.len() != expected {
        return Err(LongFrameError::LengthMismatch {
            declared: expected,
            actual: bytes.len(),
        });
    }
    Ok(LongFrame {
        command: u16::from_le_bytes([bytes[COMMAND_OFFSET], bytes[COMMAND_OFFSET + 1]]),
        sequence: u16::from_le_bytes([bytes[SEQUENCE_OFFSET], bytes[SEQUENCE_OFFSET + 1]]),
        payload: bytes[HEADER_LENGTH..expected - CHECKSUM_LENGTH].to_vec(),
    })
}

/// Header, payload and CRC, once the header has arrived.
fn declared_frame_length(bytes: &[u8]) -> Result<usize, LongFrameError> {
    if !bytes.starts_with(&MAGIC) {
        return Err(LongFrameError::MissingMagic);
    }
    if bytes.len() < HEADER_LENGTH {
        return Err(LongFrameError::FrameTooShort {
            length: bytes.len(),
        });
    }
    if bytes[VERSION_OFFSET] != VERSION {
        return Err(LongFrameError::UnsupportedVersion {
            version: bytes[VERSION_OFFSET],
        });
    }
    let declared = usize::from(u16::from_le_bytes([
        bytes[LENGTH_OFFSET],
        bytes[LENGTH_OFFSET + 1],
    ]));
    if declared < HEADER_LENGTH {
        return Err(LongFrameError::DeclaredLengthBelowHeader { declared });
    }
    Ok(declared + CHECKSUM_LENGTH)
}

/// CRC-16/CCITT-FALSE: polynomial 0x1021, initial value FFFF, no reflection, no final XOR.
fn crc_ccitt_false(bytes: &[u8]) -> u16 {
    bytes.iter().fold(CRC_CCITT_INITIAL, |crc, &byte| {
        (0..BITS_PER_BYTE).fold(crc ^ (u16::from(byte) << BITS_PER_BYTE), |crc, _| {
            if crc & CRC_TOP_BIT == CRC_TOP_BIT {
                (crc << 1) ^ CRC_CCITT_POLYNOMIAL
            } else {
                crc << 1
            }
        })
    })
}

/// Joins `33` chunks: a frame starts on a chunk whose bytes begin `da ad da ad` and ends after its CRC.
#[derive(Debug, Default)]
pub struct LongFrameAssembler {
    pending: Vec<u8>,
}

impl LongFrameAssembler {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Option<LongFrame>, LongFrameError> {
        let frame_bytes = chunk
            .strip_prefix(&[CHUNK_PREFIX])
            .ok_or(LongFrameError::MissingChunkPrefix)?;
        if self.pending.is_empty() && !frame_bytes.starts_with(&MAGIC) {
            return Err(LongFrameError::ContinuationWithoutStart);
        }
        self.pending.extend_from_slice(frame_bytes);
        if self.pending.len() < HEADER_LENGTH {
            return Ok(None);
        }
        match declared_frame_length(&self.pending) {
            Ok(expected) if self.pending.len() < expected => Ok(None),
            _ => {
                let frame = decode_long_frame(&self.pending);
                self.pending.clear();
                frame.map(Some)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLEEP_SYNC_START: [u8; 19] = [
        0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x04, 0x00, 0x01, 0x00, 0x00, 0x07, 0x01,
        0x00, 0x00, 0xA0, 0x27,
    ];

    fn sleep_sync_start() -> LongFrame {
        LongFrame {
            command: 0x0004,
            sequence: 1,
            payload: vec![0x00, 0x07, 0x01, 0x00, 0x00],
        }
    }

    fn ten_byte_payload_frame() -> LongFrame {
        LongFrame {
            command: 0x0004,
            sequence: 2,
            payload: (1..=10).collect(),
        }
    }

    #[test]
    fn computes_the_crc_16_ccitt_false_check_value() {
        assert_eq!(crc_ccitt_false(b"123456789"), 0x29B1);
    }

    #[test]
    fn writes_the_documented_sleep_sync_start_in_one_chunk() {
        assert_eq!(
            sleep_sync_start().writes(20),
            Ok(vec![SLEEP_SYNC_START.to_vec()])
        );
    }

    #[test]
    fn splits_a_longer_frame_into_20_byte_writes() {
        assert_eq!(
            ten_byte_payload_frame().writes(20),
            Ok(vec![
                vec![
                    0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x15, 0x00, 0x04, 0x00, 0x02, 0x00, 0x01,
                    0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08
                ],
                vec![0x33, 0x09, 0x0A, 0x4C, 0x93],
            ])
        );
    }

    #[test]
    fn rejects_a_write_with_room_for_the_prefix_only() {
        assert_eq!(
            sleep_sync_start().writes(1),
            Err(LongFrameError::WriteTooShort { write_length: 1 })
        );
    }

    #[test]
    fn rejects_a_payload_beyond_the_length_field() {
        let frame = LongFrame {
            command: 0x0004,
            sequence: 2,
            payload: vec![0; usize::from(u16::MAX)],
        };

        assert_eq!(
            frame.encode(),
            Err(LongFrameError::PayloadTooLong {
                length: usize::from(u16::MAX)
            })
        );
    }

    #[test]
    fn decodes_a_frame_with_its_command_sequence_and_payload() {
        assert_eq!(
            decode_long_frame(&SLEEP_SYNC_START[1..]),
            Ok(sleep_sync_start())
        );
    }

    #[test]
    fn rejects_bytes_without_the_magic() {
        assert_eq!(
            decode_long_frame(&SLEEP_SYNC_START[2..]),
            Err(LongFrameError::MissingMagic)
        );
    }

    #[test]
    fn rejects_a_frame_of_another_version() {
        let mut other_version = SLEEP_SYNC_START[1..].to_vec();
        other_version[VERSION_OFFSET] = 0x02;

        assert_eq!(
            decode_long_frame(&other_version),
            Err(LongFrameError::UnsupportedVersion { version: 2 })
        );
    }

    #[test]
    fn rejects_a_header_cut_short() {
        assert_eq!(
            decode_long_frame(&SLEEP_SYNC_START[1..11]),
            Err(LongFrameError::FrameTooShort { length: 10 })
        );
    }

    #[test]
    fn rejects_a_frame_missing_its_crc() {
        assert_eq!(
            decode_long_frame(&SLEEP_SYNC_START[1..17]),
            Err(LongFrameError::LengthMismatch {
                declared: 18,
                actual: 16
            })
        );
    }

    #[test]
    fn rejects_a_declared_length_shorter_than_the_header() {
        let mut short_length = SLEEP_SYNC_START[1..].to_vec();
        short_length[LENGTH_OFFSET] = 0x05;

        assert_eq!(
            decode_long_frame(&short_length),
            Err(LongFrameError::DeclaredLengthBelowHeader { declared: 5 })
        );
    }

    #[test]
    fn tells_a_long_frame_chunk_from_a_short_frame_by_its_prefix() {
        assert_eq!(
            (
                is_long_frame_chunk(&SLEEP_SYNC_START),
                is_long_frame_chunk(&[0x02, 0x01])
            ),
            (true, false)
        );
    }

    #[test]
    fn assembles_a_frame_from_its_writes() {
        let mut assembler = LongFrameAssembler::default();
        let writes = ten_byte_payload_frame().writes(20).unwrap();
        let first = assembler.push(&writes[0]);
        let second = assembler.push(&writes[1]);

        assert_eq!(
            (first, second),
            (Ok(None), Ok(Some(ten_byte_payload_frame())))
        );
    }

    #[test]
    fn waits_for_a_header_split_across_chunks() {
        let mut assembler = LongFrameAssembler::default();

        assert_eq!(assembler.push(&SLEEP_SYNC_START[..6]), Ok(None));
    }

    #[test]
    fn starts_over_after_a_completed_frame() {
        let mut assembler = LongFrameAssembler::default();
        assembler.push(&SLEEP_SYNC_START).unwrap();

        assert_eq!(
            assembler.push(&[0x33, 0x09]),
            Err(LongFrameError::ContinuationWithoutStart)
        );
    }

    #[test]
    fn starts_over_after_a_frame_it_cannot_read() {
        let mut assembler = LongFrameAssembler::default();
        let mut other_version = SLEEP_SYNC_START;
        other_version[1 + VERSION_OFFSET] = 0x02;
        assembler.push(&other_version).unwrap_err();

        assert_eq!(
            assembler.push(&SLEEP_SYNC_START),
            Ok(Some(sleep_sync_start()))
        );
    }

    #[test]
    fn rejects_a_chunk_without_the_33_prefix() {
        let mut assembler = LongFrameAssembler::default();

        assert_eq!(
            assembler.push(&SLEEP_SYNC_START[1..]),
            Err(LongFrameError::MissingChunkPrefix)
        );
    }
}
