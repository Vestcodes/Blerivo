use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    MissingHeader,
    FrameTooShort { length: usize },
    LengthMismatch { declared: usize, actual: usize },
    ValueLengthMismatch { declared: usize, actual: usize },
    ChecksumMismatch { declared: u32, computed: u32 },
    ContinuationWithoutStart,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::MissingHeader => write!(formatter, "frame does not start with AB"),
            Error::FrameTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a frame header")
            }
            Error::LengthMismatch { declared, actual } => {
                write!(
                    formatter,
                    "frame declares {declared} bytes but has {actual}"
                )
            }
            Error::ValueLengthMismatch { declared, actual } => {
                write!(
                    formatter,
                    "value declares {declared} bytes but has {actual}"
                )
            }
            Error::ChecksumMismatch { declared, computed } => write!(
                formatter,
                "frame checksum {declared:#x} does not match {computed:#x}"
            ),
            Error::ContinuationWithoutStart => {
                write!(formatter, "continuation chunk arrived before a frame start")
            }
        }
    }
}

impl std::error::Error for Error {}
