use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    FrameTooShort { length: usize },
    PayloadTooShort { length: usize, minimum: usize },
    TimeOutOfRange,
    TimeZoneNotAscii,
    UnknownPage { page: u8 },
    UnsupportedHistory { subtype: u8 },
    MissingCharacteristic { uuid: u16 },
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
            Error::PayloadTooShort { length, minimum } => {
                write!(
                    formatter,
                    "payload of {length} bytes is shorter than {minimum}"
                )
            }
            Error::TimeOutOfRange => write!(formatter, "time does not fit unsigned 32-bit seconds"),
            Error::TimeZoneNotAscii => write!(formatter, "time-zone id is not ASCII"),
            Error::UnknownPage { page } => {
                write!(formatter, "history page {page} is neither half of the day")
            }
            Error::UnsupportedHistory { subtype } => {
                write!(formatter, "history subtype {subtype:#04x} is not supported")
            }
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch has no {uuid:04X} characteristic")
            }
        }
    }
}

impl std::error::Error for Error {}
