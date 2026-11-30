use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    FrameTooShort { length: usize },
    PayloadTooShort { length: usize, needed: usize },
    MissingPacket { serial: u8 },
    MissingItems { expected: usize, actual: usize },
    InvalidRecordLength { length: usize, record_length: usize },
    WorkoutFailed { status: u8 },
    PacketOutOfOrder { expected: u32, actual: u32 },
    DataLengthMismatch { declared: usize, actual: usize },
    MissingCharacteristic { uuid: u16 },
    FirmwareUpdateRequired,
    BindRefused { code: u8 },
    TimeOutOfRange,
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
            Error::InvalidRecordLength {
                length,
                record_length,
            } => write!(
                formatter,
                "{length} bytes are not whole {record_length}-byte entries"
            ),
            Error::WorkoutFailed { status } => {
                write!(
                    formatter,
                    "watch answered the workout request with status {status}"
                )
            }
            Error::PacketOutOfOrder { expected, actual } => {
                write!(
                    formatter,
                    "expected data packet {expected} but got {actual}"
                )
            }
            Error::DataLengthMismatch { declared, actual } => {
                write!(
                    formatter,
                    "workout data declares {declared} bytes but has {actual}"
                )
            }
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch has no characteristic {uuid:04X}")
            }
            Error::FirmwareUpdateRequired => {
                write!(formatter, "watch must update its firmware before it binds")
            }
            Error::BindRefused { code } => {
                write!(formatter, "watch refused the bind with result {code}")
            }
            Error::TimeOutOfRange => write!(formatter, "time does not fit unsigned 32-bit seconds"),
        }
    }
}

impl std::error::Error for Error {}
