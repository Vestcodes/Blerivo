use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    FrameTooShort { length: usize },
    PayloadTooShort { length: usize, needed: usize },
    MissingPacket { serial: u8 },
    MissingItems { expected: usize, actual: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(
                    formatter,
                    "payload of {length} bytes does not fit a short frame"
                )
            }
            Error::FrameTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a short frame")
            }
            Error::PayloadTooShort { length, needed } => {
                write!(
                    formatter,
                    "payload of {length} bytes is shorter than {needed}"
                )
            }
            Error::MissingPacket { serial } => {
                write!(formatter, "packet {serial} is missing")
            }
            Error::MissingItems { expected, actual } => {
                write!(
                    formatter,
                    "{expected} items are declared but only {actual} arrived"
                )
            }
        }
    }
}

impl std::error::Error for Error {}
