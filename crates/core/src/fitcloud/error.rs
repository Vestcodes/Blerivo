use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong {
        length: usize,
    },
    MissingHeader,
    FrameTooShort {
        length: usize,
    },
    LengthMismatch {
        declared: usize,
        actual: usize,
    },
    ChecksumMismatch {
        declared: u16,
        computed: u16,
    },
    MalformedAck,
    PacketTooShort {
        length: usize,
    },
    ValueOverrun {
        key: u8,
        declared: usize,
        available: usize,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(formatter, "payload of {length} bytes does not fit a frame")
            }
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
            Error::ChecksumMismatch { declared, computed } => write!(
                formatter,
                "frame checksum {declared:#06x} does not match {computed:#06x}"
            ),
            Error::MalformedAck => write!(formatter, "ACK frame carries a length or checksum"),
            Error::PacketTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a packet")
            }
            Error::ValueOverrun {
                key,
                declared,
                available,
            } => write!(
                formatter,
                "key {key:#04x} declares {declared} value bytes but {available} remain"
            ),
        }
    }
}

impl std::error::Error for Error {}
