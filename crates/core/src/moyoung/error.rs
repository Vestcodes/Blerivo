use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    MissingHeader,
    TruncatedFrame { expected: usize, actual: usize },
    OversizedFrame { expected: usize, actual: usize },
    ContinuationWithoutStart,
    InvalidActivityLength { length: usize },
    ClockOutOfRange,
    InvalidRecordLength { length: usize, record_length: usize },
    InvalidPartIndex { index: u8 },
    EmptyPayload,
    PayloadTooShort { length: usize, minimum: usize },
    UnexpectedSubcommand { subcommand: u8 },
    InvalidDay { day: u8 },
    InvalidRecordIndex { index: u8 },
    UnknownPacketType { code: u8 },
    MissingStartPacket,
    UnexpectedPayloadLength { length: usize, expected: usize },
    UnknownVital { code: u8 },
    MissingCharacteristic { uuid: u16 },
    BindRefused,
    InvalidSavedState,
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
            Error::InvalidActivityLength { length } => {
                write!(
                    formatter,
                    "today's activity value has {length} bytes, expected 9 or 12"
                )
            }
            Error::ClockOutOfRange => write!(formatter, "time is outside the watch clock range"),
            Error::InvalidRecordLength {
                length,
                record_length,
            } => write!(
                formatter,
                "{length} bytes are not whole {record_length}-byte records"
            ),
            Error::InvalidPartIndex { index } => {
                write!(formatter, "part index {index} is not 0 to 7")
            }
            Error::EmptyPayload => write!(formatter, "reply payload is empty"),
            Error::PayloadTooShort { length, minimum } => {
                write!(
                    formatter,
                    "payload of {length} bytes is shorter than {minimum}"
                )
            }
            Error::UnexpectedSubcommand { subcommand } => {
                write!(
                    formatter,
                    "subcommand {subcommand:#04x} is not handled here"
                )
            }
            Error::InvalidDay { day } => write!(formatter, "day {day} is outside the stored days"),
            Error::InvalidRecordIndex { index } => {
                write!(formatter, "record {index} is not one of the stored records")
            }
            Error::UnknownPacketType { code } => {
                write!(formatter, "packet type {code} is not documented")
            }
            Error::MissingStartPacket => {
                write!(formatter, "packets do not begin with a start packet")
            }
            Error::UnexpectedPayloadLength { length, expected } => {
                write!(formatter, "payload has {length} bytes, expected {expected}")
            }
            Error::UnknownVital { code } => write!(formatter, "vital {code} is not documented"),
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch has no {uuid:04X} characteristic")
            }
            Error::BindRefused => write!(formatter, "watch refused the bind"),
            Error::InvalidSavedState => write!(formatter, "saved state is not a moyoung bind id"),
        }
    }
}

impl std::error::Error for Error {}
