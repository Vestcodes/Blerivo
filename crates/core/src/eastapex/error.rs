use std::fmt;

use crate::protobuf;
use crate::session::Characteristic;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    MissingHeader,
    MissingTrailer,
    FrameTooShort { length: usize },
    LengthMismatch { declared: usize, actual: usize },
    ContinuationWithoutStart,
    MtuTooSmall { mtu: u32 },
    Protobuf(protobuf::Error),
    UnexpectedCommand { expected: u16, actual: u16 },
    Rejected { code: u64 },
    ValueOutOfRange { field: &'static str, value: u64 },
    MissingCharacteristic { characteristic: Characteristic },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(formatter, "payload of {length} bytes does not fit a frame")
            }
            Error::MissingHeader => write!(formatter, "frame does not start with EA"),
            Error::MissingTrailer => write!(formatter, "frame does not end with EF"),
            Error::FrameTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a frame")
            }
            Error::LengthMismatch { declared, actual } => {
                write!(
                    formatter,
                    "frame declares {declared} bytes but has {actual}"
                )
            }
            Error::ContinuationWithoutStart => {
                write!(formatter, "continuation piece arrived before a frame start")
            }
            Error::MtuTooSmall { mtu } => {
                write!(formatter, "MTU of {mtu} bytes leaves no room for a piece")
            }
            Error::Protobuf(error) => write!(formatter, "malformed message: {error}"),
            Error::UnexpectedCommand { expected, actual } => {
                write!(formatter, "expected command {expected} but got {actual}")
            }
            Error::Rejected { code } => {
                write!(
                    formatter,
                    "watch rejected the command with error code {code}"
                )
            }
            Error::ValueOutOfRange { field, value } => {
                write!(formatter, "{field} {value} is out of range")
            }
            Error::MissingCharacteristic { characteristic } => {
                write!(
                    formatter,
                    "watch lacks characteristic {:032X} of service {:032X}",
                    characteristic.uuid.0, characteristic.service.0
                )
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<protobuf::Error> for Error {
    fn from(error: protobuf::Error) -> Self {
        Error::Protobuf(error)
    }
}
