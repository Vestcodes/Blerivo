use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    FrameTooShort { length: usize },
    MissingHeader,
    MissingTrailer,
    LengthMismatch { declared: usize, actual: usize },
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
        }
    }
}

impl std::error::Error for Error {}
