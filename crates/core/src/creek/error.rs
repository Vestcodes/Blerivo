use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    MessageTooLong { length: usize },
    PacketTooShort { length: usize },
    UnsupportedFrameType { frame_type: u8 },
    ContinuationWithoutStart,
    SequenceMismatch { expected: u8, actual: u8 },
    LengthBelowHeader { total_length: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::MessageTooLong { length } => {
                write!(formatter, "message of {length} bytes does not fit a frame")
            }
            Error::PacketTooShort { length } => {
                write!(
                    formatter,
                    "{length} bytes are too short for a packet header"
                )
            }
            Error::UnsupportedFrameType { frame_type } => {
                write!(
                    formatter,
                    "frame type {frame_type:#04x} is not a command packet"
                )
            }
            Error::ContinuationWithoutStart => {
                write!(
                    formatter,
                    "continuation packet arrived before a start packet"
                )
            }
            Error::SequenceMismatch { expected, actual } => write!(
                formatter,
                "continuation of message {actual} arrived while joining message {expected}"
            ),
            Error::LengthBelowHeader { total_length } => {
                write!(
                    formatter,
                    "total length {total_length} is shorter than the header"
                )
            }
        }
    }
}

impl std::error::Error for Error {}
