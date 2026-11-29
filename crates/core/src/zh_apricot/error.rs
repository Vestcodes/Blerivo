use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidPacketSize { size: usize },
    TooManyPackets { count: usize },
    PacketTooShort { length: usize },
    UnknownControlFrame,
    UnexpectedControlFrame,
    PacketWithoutHeader,
    PacketIndexOutOfRange { index: u16, packet_count: u16 },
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
        }
    }
}

impl std::error::Error for Error {}
