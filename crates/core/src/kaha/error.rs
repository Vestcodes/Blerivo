use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    FrameTooShort { length: usize },
    LengthMismatch { declared: usize, actual: usize },
    ContinuationWithoutStart,
    SequenceGap { expected: u16, actual: u16 },
    YearOutOfRange { year: u16 },
    PayloadTooShort { length: usize, minimum: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(formatter, "payload of {length} bytes does not fit a frame")
            }
            Error::FrameTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a frame header")
            }
            Error::LengthMismatch { declared, actual } => {
                write!(
                    formatter,
                    "frame declares {declared} bytes but has {actual}"
                )
            }
            Error::ContinuationWithoutStart => {
                write!(
                    formatter,
                    "multipacket continuation arrived before its first packet"
                )
            }
            Error::SequenceGap { expected, actual } => {
                write!(
                    formatter,
                    "expected packet {expected} but received {actual}"
                )
            }
            Error::YearOutOfRange { year } => {
                write!(formatter, "year {year} does not fit the watch clock")
            }
            Error::PayloadTooShort { length, minimum } => {
                write!(
                    formatter,
                    "payload of {length} bytes is shorter than {minimum}"
                )
            }
        }
    }
}

impl std::error::Error for Error {}
