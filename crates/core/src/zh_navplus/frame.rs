use std::ops::Range;

use super::Error;

const HEADER: u8 = 0xAB;
const SECOND_HEADER_BYTE: u8 = 0x00;
const PHONE_CHECKSUM: [u8; 4] = [0x00; 4];
const REQUEST_COMMAND: u8 = 0x01;
const NO_FLAGS: u8 = 0x00;
const COMMAND_HEADER_LENGTH: u16 = 5;
const CRC8_MODE: u8 = 0;
const CRC32_MODE: u8 = 1;
const HEADER_LENGTH: usize = 13;
const LENGTH_OVERHEAD: usize = 8;
const LENGTH_RANGE: Range<usize> = 2..4;
const LOW_LENGTH_OFFSET: usize = 3;
const CHECKSUM_RANGE: Range<usize> = 4..8;
const CRC8_OFFSET: usize = 4;
const COMMAND_OFFSET: usize = 8;
const KEY_OFFSET: usize = 10;
const VALUE_LENGTH_RANGE: Range<usize> = 11..13;
const CRC8_POLYNOMIAL: u8 = 0x97;
const CRC8_TOP_BIT: u8 = 0x80;
const CRC32_CONSTANT: u32 = 0x14C1_1DB7;
const CRC32_INITIAL: u32 = 0xFFFF_FFFF;
const CRC32_TOP_SHIFT: u32 = 24;
const CRC32_TOP_BIT: u32 = 0x8000_0000;
const BITS_PER_BYTE: usize = 8;

pub(super) const REPORT_COMMAND: u8 = 0x03;
pub(super) const STEPS_KEY: u8 = 0x02;
pub(super) const SLEEP_KEY: u8 = 0x03;
pub(super) const HEART_RATE_KEY: u8 = 0x0D;
pub(super) const BLOOD_PRESSURE_KEY: u8 = 0x10;

/// The only reports the vendor SDK checks; the others are taken as they arrive.
const CHECKSUMMED_REPORT_KEYS: [u8; 4] = [STEPS_KEY, SLEEP_KEY, HEART_RATE_KEY, BLOOD_PRESSURE_KEY];

/// How the watch checksums its frames: CRC-8 until its basic parameters ask for CRC-32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChecksumMode {
    #[default]
    Crc8,
    Crc32,
}

impl TryFrom<u8> for ChecksumMode {
    type Error = Error;

    fn try_from(code: u8) -> Result<Self, Error> {
        match code {
            CRC8_MODE => Ok(ChecksumMode::Crc8),
            CRC32_MODE => Ok(ChecksumMode::Crc32),
            mode => Err(Error::UnknownChecksumMode { mode }),
        }
    }
}

/// `[AB][00][length u16 BE = total - 8][checksum, 4 bytes][command][00][key][value length u16 BE][value]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub command: u8,
    pub key: u8,
    pub value: Vec<u8>,
}

impl Frame {
    fn is_checksummed(&self) -> bool {
        self.command == REPORT_COMMAND && CHECKSUMMED_REPORT_KEYS.contains(&self.key)
    }
}

/// A phone request; the phone always leaves the checksum zero.
pub(super) fn request_frame(key: u8, value: &[u8]) -> Vec<u8> {
    let value_length = u16::try_from(value.len()).expect("command values are a few bytes");
    let length = value_length + COMMAND_HEADER_LENGTH;
    let mut frame = vec![HEADER, SECOND_HEADER_BYTE];
    frame.extend(length.to_be_bytes());
    frame.extend(PHONE_CHECKSUM);
    frame.extend([REQUEST_COMMAND, NO_FLAGS, key]);
    frame.extend(value_length.to_be_bytes());
    frame.extend_from_slice(value);
    frame
}

pub fn decode_frame(bytes: &[u8], checksum: ChecksumMode) -> Result<Frame, Error> {
    let expected = declared_length(bytes)?;
    if bytes.len() != expected {
        return Err(Error::LengthMismatch {
            declared: expected,
            actual: bytes.len(),
        });
    }
    let value = &bytes[HEADER_LENGTH..];
    let value_length = usize::from(read_u16(bytes, VALUE_LENGTH_RANGE));
    if value.len() != value_length {
        return Err(Error::ValueLengthMismatch {
            declared: value_length,
            actual: value.len(),
        });
    }
    let frame = Frame {
        command: bytes[COMMAND_OFFSET],
        key: bytes[KEY_OFFSET],
        value: value.to_vec(),
    };
    if frame.is_checksummed() {
        verify_checksum(bytes, checksum)?;
    }
    Ok(frame)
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
    Ok(usize::from(read_u16(bytes, LENGTH_RANGE)) + LENGTH_OVERHEAD)
}

fn read_u16(bytes: &[u8], range: Range<usize>) -> u16 {
    u16::from_be_bytes([bytes[range.start], bytes[range.start + 1]])
}

fn verify_checksum(frame: &[u8], mode: ChecksumMode) -> Result<(), Error> {
    let (declared, computed) = match mode {
        ChecksumMode::Crc8 => (
            u32::from(frame[CRC8_OFFSET]),
            u32::from(crc8(crc8_range(frame))),
        ),
        ChecksumMode::Crc32 => (
            u32::from_be_bytes(
                frame[CHECKSUM_RANGE]
                    .try_into()
                    .expect("the checksum range is four bytes"),
            ),
            crc32(&frame[COMMAND_OFFSET..]),
        ),
    };
    if declared == computed {
        Ok(())
    } else {
        Err(Error::ChecksumMismatch { declared, computed })
    }
}

/// The value, bounded by the low length byte alone as the vendor does, so a long value is checked in part.
fn crc8_range(frame: &[u8]) -> &[u8] {
    let end = LENGTH_OVERHEAD + usize::from(frame[LOW_LENGTH_OFFSET]);
    frame.get(HEADER_LENGTH..end).unwrap_or_default()
}

/// CRC-8 with polynomial 0x97, initial value 0, MSB first, no reflection or final XOR.
fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |crc, &byte| {
        (0..BITS_PER_BYTE).fold(crc ^ byte, |crc, _| {
            if crc & CRC8_TOP_BIT == 0 {
                crc << 1
            } else {
                (crc << 1) ^ CRC8_POLYNOMIAL
            }
        })
    })
}

/// MSB-first CRC-32 with the vendor constant 0x14C11DB7 (not 0x04C11DB7), initial value FFFFFFFF, no final XOR.
fn crc32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(CRC32_INITIAL, |crc, &byte| {
        (0..BITS_PER_BYTE).fold(crc ^ (u32::from(byte) << CRC32_TOP_SHIFT), |crc, _| {
            if crc & CRC32_TOP_BIT == 0 {
                crc << 1
            } else {
                (crc << 1) ^ CRC32_CONSTANT
            }
        })
    })
}

/// Joins notification chunks: a frame starts on AB, and later chunks continue it until its declared length.
#[derive(Debug, Default)]
pub struct FrameAssembler {
    pending: Vec<u8>,
}

impl FrameAssembler {
    /// Returns the frame's bytes once they are complete, for `decode_frame`.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        if self.pending.is_empty() && chunk.first() != Some(&HEADER) {
            return Err(Error::ContinuationWithoutStart);
        }
        self.pending.extend_from_slice(chunk);
        if self.is_complete() {
            Ok(Some(std::mem::take(&mut self.pending)))
        } else {
            Ok(None)
        }
    }

    fn is_complete(&self) -> bool {
        self.pending.len() >= LENGTH_RANGE.end
            && self.pending.len()
                >= usize::from(read_u16(&self.pending, LENGTH_RANGE)) + LENGTH_OVERHEAD
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS_CRC8: [u8; 23] = [
        0xAB, 0x00, 0x00, 0x0F, 0x53, 0x00, 0x00, 0x00, 0x03, 0x00, 0x02, 0x00, 0x0A, 0x35, 0x7C,
        0x00, 0x03, 0x00, 0x64, 0x00, 0x00, 0x00, 0xFA,
    ];
    const STEPS_CRC32: [u8; 23] = [
        0xAB, 0x00, 0x00, 0x0F, 0xC8, 0xE2, 0x90, 0xF0, 0x03, 0x00, 0x02, 0x00, 0x0A, 0x35, 0x7C,
        0x00, 0x03, 0x00, 0x64, 0x00, 0x00, 0x00, 0xFA,
    ];
    const UNCHECKED_REPORT: [u8; 17] = [
        0xAB, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x31, 0x00, 0x04, 0x00, 0xF7,
        0x01, 0x80,
    ];
    const STEPS_WITH_AB_IN_VALUE: [u8; 19] = [
        0xAB, 0x00, 0x00, 0x0B, 0xED, 0x00, 0x00, 0x00, 0x03, 0x00, 0x02, 0x00, 0x06, 0x35, 0x7C,
        0x00, 0x01, 0xAB, 0xCD,
    ];

    #[test]
    fn decodes_a_report_with_a_crc_8_checksum() {
        assert_eq!(
            decode_frame(&STEPS_CRC8, ChecksumMode::Crc8),
            Ok(Frame {
                command: 0x03,
                key: 0x02,
                value: STEPS_CRC8[13..].to_vec(),
            })
        );
    }

    #[test]
    fn decodes_a_report_with_a_crc_32_checksum() {
        let frame = decode_frame(&STEPS_CRC32, ChecksumMode::Crc32);

        assert_eq!(frame.map(|frame| frame.key), Ok(0x02));
    }

    #[test]
    fn rejects_a_report_whose_checksum_does_not_match() {
        assert_eq!(
            decode_frame(&STEPS_CRC32, ChecksumMode::Crc8),
            Err(Error::ChecksumMismatch {
                declared: 0xC8,
                computed: 0x53
            })
        );
    }

    #[test]
    fn checks_only_the_low_length_byte_range_of_a_long_frame() {
        let mut frame = vec![
            0xAB, 0x00, 0x01, 0x29, 0x2F, 0x00, 0x00, 0x00, 0x03, 0x00, 0x0D, 0x01, 0x24, 0x35,
            0x7C, 0x00, 0x00,
        ];
        frame.extend([72; 288]);

        assert!(decode_frame(&frame, ChecksumMode::Crc8).is_ok());
    }

    #[test]
    fn takes_a_report_the_vendor_does_not_check_as_it_arrives() {
        let frame = decode_frame(&UNCHECKED_REPORT, ChecksumMode::Crc8);

        assert_eq!(
            frame.map(|frame| frame.value),
            Ok(vec![0x00, 0xF7, 0x01, 0x80])
        );
    }

    #[test]
    fn rejects_bytes_without_the_ab_header() {
        assert_eq!(
            decode_frame(&STEPS_CRC8[1..], ChecksumMode::Crc8),
            Err(Error::MissingHeader)
        );
    }

    #[test]
    fn rejects_bytes_shorter_than_the_header() {
        assert_eq!(
            decode_frame(&STEPS_CRC8[..12], ChecksumMode::Crc8),
            Err(Error::FrameTooShort { length: 12 })
        );
    }

    #[test]
    fn rejects_a_frame_longer_than_declared() {
        let mut longer = STEPS_CRC8.to_vec();
        longer.push(0x00);

        assert_eq!(
            decode_frame(&longer, ChecksumMode::Crc8),
            Err(Error::LengthMismatch {
                declared: 23,
                actual: 24
            })
        );
    }

    #[test]
    fn rejects_a_value_length_that_disagrees_with_the_frame_length() {
        let mut frame = UNCHECKED_REPORT;
        frame[12] = 0x05;

        assert_eq!(
            decode_frame(&frame, ChecksumMode::Crc8),
            Err(Error::ValueLengthMismatch {
                declared: 5,
                actual: 4
            })
        );
    }

    #[test]
    fn assembles_a_frame_split_across_notifications() {
        let mut assembler = FrameAssembler::default();
        let first = assembler.push(&STEPS_CRC8[..20]);
        let second = assembler.push(&STEPS_CRC8[20..]);

        assert_eq!((first, second), (Ok(None), Ok(Some(STEPS_CRC8.to_vec()))));
    }

    #[test]
    fn continues_a_pending_frame_on_a_chunk_that_starts_with_ab() {
        let mut assembler = FrameAssembler::default();
        let _ = assembler.push(&STEPS_WITH_AB_IN_VALUE[..17]);

        assert_eq!(
            assembler.push(&STEPS_WITH_AB_IN_VALUE[17..]),
            Ok(Some(STEPS_WITH_AB_IN_VALUE.to_vec()))
        );
    }

    #[test]
    fn rejects_a_continuation_before_any_frame_start() {
        let mut assembler = FrameAssembler::default();

        assert_eq!(
            assembler.push(&STEPS_CRC8[5..]),
            Err(Error::ContinuationWithoutStart)
        );
    }
}
