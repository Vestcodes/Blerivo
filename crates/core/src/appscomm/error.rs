use std::fmt;

use super::AckStatus;
use crate::session::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    FrameTooShort { length: usize },
    MissingHeader,
    MissingTrailer,
    LengthMismatch { declared: usize, actual: usize },
    PayloadTooShort { length: usize, minimum: usize },
    UnexpectedPayloadLength { length: usize, expected: usize },
    UtcOffsetOutOfRange { minutes: i16 },
    MissingCharacteristic { uuid: Uuid },
    CommandFailed { command: u8, status: AckStatus },
    WatchNotBound,
    InvalidSavedState,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(formatter, "payload of {length} bytes does not fit a frame")
            }
            Error::FrameTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a frame")
            }
            Error::MissingHeader => write!(formatter, "frame does not start with 6F"),
            Error::MissingTrailer => write!(formatter, "frame does not end with 8F"),
            Error::LengthMismatch { declared, actual } => {
                write!(
                    formatter,
                    "frame declares {declared} bytes but has {actual}"
                )
            }
            Error::PayloadTooShort { length, minimum } => {
                write!(
                    formatter,
                    "payload of {length} bytes is shorter than {minimum}"
                )
            }
            Error::UnexpectedPayloadLength { length, expected } => {
                write!(formatter, "payload has {length} bytes, expected {expected}")
            }
            Error::UtcOffsetOutOfRange { minutes } => {
                write!(
                    formatter,
                    "UTC offset of {minutes} minutes does not fit the clock"
                )
            }
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch lacks characteristic {:032x}", uuid.0)
            }
            Error::CommandFailed { command, status } => {
                write!(
                    formatter,
                    "watch answered command {command:02X} with {status:?}"
                )
            }
            Error::WatchNotBound => {
                write!(formatter, "watch no longer holds the bind; pair it again")
            }
            Error::InvalidSavedState => {
                write!(formatter, "saved state is not an appscomm pairing")
            }
        }
    }
}

impl std::error::Error for Error {}
