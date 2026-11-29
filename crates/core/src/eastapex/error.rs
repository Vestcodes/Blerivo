use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    MissingHeader,
    MissingTrailer,
    FrameTooShort { length: usize },
    LengthMismatch { declared: usize, actual: usize },
    ContinuationWithoutStart,
    MtuTooSmall { mtu: u32 },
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
        }
    }
}

impl std::error::Error for Error {}
