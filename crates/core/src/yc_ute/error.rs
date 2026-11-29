use std::fmt;

use crate::session::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    UnexpectedFrame { frame: Vec<u8> },
    FrameTooShort { length: usize, minimum: usize },
    ContinuationWithoutStart,
    InvalidRecordLength { length: usize, record_length: usize },
    NoReplyLayout,
    ChecksumMismatch { expected: u8, actual: u8 },
    DayBlockTooShort { length: usize },
    TooManyReadings { count: usize, maximum: usize },
    MissingCharacteristic { uuid: Uuid },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnexpectedFrame { frame } => {
                write!(
                    formatter,
                    "frame {} is not part of this exchange",
                    hex(frame)
                )
            }
            Error::FrameTooShort { length, minimum } => {
                write!(
                    formatter,
                    "frame of {length} bytes is shorter than {minimum}"
                )
            }
            Error::ContinuationWithoutStart => {
                write!(formatter, "data arrived before the record it belongs to")
            }
            Error::InvalidRecordLength {
                length,
                record_length,
            } => {
                write!(
                    formatter,
                    "{length} bytes are not whole {record_length}-byte records"
                )
            }
            Error::NoReplyLayout => {
                write!(formatter, "the replies to this request are not documented")
            }
            Error::ChecksumMismatch { expected, actual } => {
                write!(
                    formatter,
                    "history XOR is {actual:02x} but the watch sent {expected:02x}"
                )
            }
            Error::DayBlockTooShort { length } => {
                write!(formatter, "day block of {length} bytes has no full date")
            }
            Error::TooManyReadings { count, maximum } => {
                write!(
                    formatter,
                    "block holds {count} readings, more than {maximum}"
                )
            }
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch lacks characteristic {:032X}", uuid.0)
            }
        }
    }
}

impl std::error::Error for Error {}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_an_unexpected_frame_in_hex() {
        let error = Error::UnexpectedFrame {
            frame: vec![0xF7, 0x03, 0x0A],
        };

        assert_eq!(
            error.to_string(),
            "frame f7030a is not part of this exchange"
        );
    }
}
