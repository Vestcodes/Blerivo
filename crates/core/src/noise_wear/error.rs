use std::fmt;

use super::{AckCode, Format};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PacketTooShort { length: usize },
    ControlLengthMismatch { expected: usize, actual: usize },
    InvalidAckLength { declared: usize, actual: usize },
    UnknownControlType { packet_type: u8 },
    TooManyPackets { count: usize },
    MtuTooSmall { device_mtu: u32 },
    SessionMismatch { expected: u16, actual: u16 },
    TransferRefused { code: AckCode },
    PacketNumberOutOfRange { number: u16, total: u16 },
    PayloadTooShort { length: usize },
    ChecksumMismatch { declared: u16, computed: u16 },
    UnexpectedFormat { expected: Format, actual: Format },
    TokenLength { length: usize },
    InvalidSecretKey,
    InvalidPublicKey { length: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PacketTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a packet")
            }
            Error::ControlLengthMismatch { expected, actual } => write!(
                formatter,
                "control packet has {actual} bytes instead of {expected}"
            ),
            Error::InvalidAckLength { declared, actual } => write!(
                formatter,
                "ack declares {declared} bytes, has {actual}, and must be 8 plus 2 per packet number"
            ),
            Error::UnknownControlType { packet_type } => {
                write!(
                    formatter,
                    "control packet type {packet_type:#04x} is unknown"
                )
            }
            Error::TooManyPackets { count } => {
                write!(formatter, "{count} packets do not fit a u16 count")
            }
            Error::MtuTooSmall { device_mtu } => {
                write!(
                    formatter,
                    "MTU of {device_mtu} bytes leaves no room for data"
                )
            }
            Error::SessionMismatch { expected, actual } => {
                write!(formatter, "expected session {expected} but got {actual}")
            }
            Error::TransferRefused { code } => {
                write!(formatter, "watch refused the transfer with {code:?}")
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
            Error::UnexpectedFormat { expected, actual } => {
                write!(formatter, "expected format {expected:?} but got {actual:?}")
            }
            Error::TokenLength { length } => {
                write!(formatter, "watch token has {length} bytes instead of 32")
            }
            Error::InvalidSecretKey => {
                write!(
                    formatter,
                    "secret scalar is zero or not below the P-256 order"
                )
            }
            Error::InvalidPublicKey { length } => write!(
                formatter,
                "{length}-byte watch key is not a P-256 point as X and Y"
            ),
        }
    }
}

impl std::error::Error for Error {}
