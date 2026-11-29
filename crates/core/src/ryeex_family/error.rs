use std::fmt;

use crate::protobuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PacketTooShort { length: usize },
    TooManyPackets { count: usize },
    PacketNumberOutOfRange { number: u16, total: u16 },
    PayloadTooShort { length: usize },
    ChecksumMismatch { declared: u16, computed: u16 },
    Protobuf(protobuf::Error),
    ValueOutOfRange { field: &'static str, value: u64 },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PacketTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a packet")
            }
            Error::TooManyPackets { count } => {
                write!(formatter, "{count} packets do not fit a u16 count")
            }
            Error::PacketNumberOutOfRange { number, total } => {
                write!(formatter, "packet number {number} is outside 1 to {total}")
            }
            Error::PayloadTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a checksum")
            }
            Error::ChecksumMismatch { declared, computed } => write!(
                formatter,
                "payload checksum {declared:#06x} does not match {computed:#06x}"
            ),
            Error::Protobuf(error) => write!(formatter, "malformed message: {error}"),
            Error::ValueOutOfRange { field, value } => {
                write!(formatter, "{field} {value} is out of range")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<protobuf::Error> for Error {
    fn from(error: protobuf::Error) -> Self {
        Error::Protobuf(error)
    }
}
