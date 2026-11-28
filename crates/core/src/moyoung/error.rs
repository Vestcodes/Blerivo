use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    MissingHeader,
    TruncatedFrame { expected: usize, actual: usize },
    OversizedFrame { expected: usize, actual: usize },
    ContinuationWithoutStart,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(formatter, "payload of {length} bytes does not fit a frame")
            }
            Error::MissingHeader => write!(formatter, "frame does not start with FE EA"),
            Error::TruncatedFrame { expected, actual } => {
                write!(formatter, "frame needs {expected} bytes but has {actual}")
            }
            Error::OversizedFrame { expected, actual } => {
                write!(formatter, "frame of {expected} bytes received {actual}")
            }
            Error::ContinuationWithoutStart => {
                write!(formatter, "continuation chunk arrived before a frame start")
            }
        }
    }
}

impl std::error::Error for Error {}
