use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    InvalidFrameLength { length: usize },
    ChecksumMismatch { declared: u8, computed: u8 },
    MissingHeader,
    FrameTooShort { length: usize },
    LengthMismatch { declared: usize, actual: usize },
    ContinuationWithoutStart,
    YearOutOfRange { year: u16 },
    BcdOutOfRange { value: u8 },
    InvalidBcd { byte: u8 },
    FrameOutOfOrder { expected: usize, actual: usize },
    MissingDataFrame,
    InvalidTimeIndex { index: u8 },
    MeasurementFailed { kind: u8, status: u8 },
    UnknownMeasurement { kind: u8 },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(formatter, "payload of {length} bytes does not fit a frame")
            }
            Error::InvalidFrameLength { length } => {
                write!(formatter, "command frames are 16 bytes, not {length}")
            }
            Error::ChecksumMismatch { declared, computed } => {
                write!(
                    formatter,
                    "frame checksum is {declared:#04x} but the bytes sum to {computed:#04x}"
                )
            }
            Error::MissingHeader => write!(formatter, "large-data frame does not start with bc"),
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
                write!(formatter, "a continuation arrived before any frame start")
            }
            Error::YearOutOfRange { year } => {
                write!(formatter, "year {year} is not 2000 to 2099")
            }
            Error::BcdOutOfRange { value } => {
                write!(formatter, "{value} does not fit two BCD digits")
            }
            Error::InvalidBcd { byte } => write!(formatter, "{byte:#04x} is not BCD"),
            Error::FrameOutOfOrder { expected, actual } => {
                write!(formatter, "expected frame {expected} but received {actual}")
            }
            Error::MissingDataFrame => {
                write!(formatter, "history reply has no first data frame")
            }
            Error::InvalidTimeIndex { index } => {
                write!(formatter, "quarter-hour index {index} is not 0 to 95")
            }
            Error::MeasurementFailed { kind, status } => {
                write!(
                    formatter,
                    "measurement type {kind:#04x} failed with status {status:#04x}"
                )
            }
            Error::UnknownMeasurement { kind } => {
                write!(formatter, "measurement type {kind:#04x} is not decoded")
            }
        }
    }
}

impl std::error::Error for Error {}
