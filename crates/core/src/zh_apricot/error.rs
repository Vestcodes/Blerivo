use std::fmt;

use crate::protobuf;
use crate::zh_common;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidPacketSize {
        size: usize,
    },
    TooManyPackets {
        count: usize,
    },
    PacketTooShort {
        length: usize,
    },
    UnknownControlFrame,
    UnexpectedControlFrame,
    PacketWithoutHeader,
    PacketIndexOutOfRange {
        index: u16,
        packet_count: u16,
    },
    Protobuf(protobuf::Error),
    UnexpectedCommand {
        expected: u64,
        actual: u64,
    },
    DeviceError {
        code: u64,
    },
    MissingField {
        field: &'static str,
    },
    ValueOutOfRange {
        field: &'static str,
        value: u64,
    },
    UnsupportedRecord,
    OddSeriesLength {
        field: &'static str,
        length: usize,
    },
    SeriesLengthMismatch {
        field: &'static str,
        length: usize,
        slots: usize,
    },
    InvalidSavedState,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidPacketSize { size } => {
                write!(formatter, "packet size {size} leaves no room for data")
            }
            Error::TooManyPackets { count } => {
                write!(
                    formatter,
                    "{count} packets exceed the 255 a command can announce"
                )
            }
            Error::PacketTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a packet")
            }
            Error::UnknownControlFrame => write!(formatter, "control frame is not recognised"),
            Error::UnexpectedControlFrame => {
                write!(formatter, "control frame arrived on a data characteristic")
            }
            Error::PacketWithoutHeader => write!(formatter, "packet arrived before a count header"),
            Error::PacketIndexOutOfRange {
                index,
                packet_count,
            } => write!(formatter, "packet {index} is outside 1 to {packet_count}"),
            Error::Protobuf(error) => write!(formatter, "malformed SEWear: {error}"),
            Error::UnexpectedCommand { expected, actual } => {
                write!(
                    formatter,
                    "expected a reply to command {expected:#x} but got {actual:#x}"
                )
            }
            Error::DeviceError { code } => write!(formatter, "watch returned error code {code}"),
            Error::MissingField { field } => write!(formatter, "reply has no {field}"),
            Error::ValueOutOfRange { field, value } => {
                write!(formatter, "{field} {value} is out of range")
            }
            Error::UnsupportedRecord => write!(formatter, "record type is not decoded yet"),
            Error::OddSeriesLength { field, length } => {
                write!(
                    formatter,
                    "{field} has {length} bytes, not whole u16 values"
                )
            }
            Error::SeriesLengthMismatch {
                field,
                length,
                slots,
            } => {
                write!(formatter, "{field} has {length} bytes for {slots} slots")
            }
            Error::InvalidSavedState => write!(formatter, "saved state is not a zh apricot token"),
        }
    }
}

impl std::error::Error for Error {}

impl From<protobuf::Error> for Error {
    fn from(error: protobuf::Error) -> Self {
        Error::Protobuf(error)
    }
}

impl From<zh_common::Error> for Error {
    fn from(error: zh_common::Error) -> Self {
        match error {
            zh_common::Error::Protobuf(error) => Error::Protobuf(error),
            zh_common::Error::MissingField { field } => Error::MissingField { field },
            zh_common::Error::ValueOutOfRange { field, value } => {
                Error::ValueOutOfRange { field, value }
            }
        }
    }
}
