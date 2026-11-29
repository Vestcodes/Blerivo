use std::fmt;

use crate::session::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    FrameTooShort { length: usize },
    LengthMismatch { declared: usize, actual: usize },
    ContinuationWithoutStart,
    SequenceGap { expected: u16, actual: u16 },
    YearOutOfRange { year: u16 },
    PayloadTooShort { length: usize, minimum: usize },
    InvalidDayOffset { day_offset: u8 },
    InvalidHourRange { start_hour: u8, end_hour: u8 },
    InvalidRecordLength { length: usize, record_length: usize },
    InvalidInterval { interval_minutes: u16 },
    MissingCharacteristic { uuid: Uuid },
    CommandRefused { command: u8, status: u8 },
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
            Error::InvalidDayOffset { day_offset } => {
                write!(formatter, "day offset {day_offset} is not 0 to 6")
            }
            Error::InvalidHourRange {
                start_hour,
                end_hour,
            } => {
                write!(
                    formatter,
                    "hours {start_hour} to {end_hour} are not a range within 0 to 23"
                )
            }
            Error::InvalidRecordLength {
                length,
                record_length,
            } => {
                write!(
                    formatter,
                    "{length} bytes are not whole {record_length}-byte records"
                )
            }
            Error::InvalidInterval { interval_minutes } => {
                write!(
                    formatter,
                    "{interval_minutes} minutes is not an interval length"
                )
            }
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch lacks characteristic {:032X}", uuid.0)
            }
            Error::CommandRefused { command, status } => {
                write!(
                    formatter,
                    "watch refused command {command:02X} with status {status}"
                )
            }
        }
    }
}

impl std::error::Error for Error {}
