use std::fmt;

use super::{AckCode, BindDecision, BindState, Format, ResponseCode};
use crate::{protobuf, ryeex_family};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PacketTooShort {
        length: usize,
    },
    ControlLengthMismatch {
        expected: usize,
        actual: usize,
    },
    InvalidAckLength {
        declared: usize,
        actual: usize,
    },
    UnknownControlType {
        packet_type: u8,
    },
    TooManyPackets {
        count: usize,
    },
    MtuTooSmall {
        device_mtu: u32,
    },
    SessionMismatch {
        expected: u16,
        actual: u16,
    },
    TransferRefused {
        code: AckCode,
    },
    PacketNumberOutOfRange {
        number: u16,
        total: u16,
    },
    PayloadTooShort {
        length: usize,
    },
    ChecksumMismatch {
        declared: u16,
        computed: u16,
    },
    UnexpectedFormat {
        expected: Format,
        actual: Format,
    },
    TokenLength {
        length: usize,
    },
    InvalidSavedState,
    InvalidSecretKey,
    InvalidPublicKey {
        length: usize,
    },
    Protobuf(protobuf::Error),
    MissingField {
        field: &'static str,
    },
    ValueOutOfRange {
        field: &'static str,
        value: u64,
    },
    UnexpectedRequest {
        cmd: u32,
    },
    UnexpectedCmd {
        expected: u32,
        actual: u32,
    },
    Rejected {
        code: ResponseCode,
    },
    MissingPart {
        sn: u32,
        total: u32,
    },
    TokenMismatch,
    TooManyKeys {
        count: usize,
    },
    MissingCharacteristic {
        uuid: u16,
    },
    UnexpectedBindState {
        expected: BindState,
        actual: BindState,
    },
    BindDeclined {
        decision: BindDecision,
    },
    ClockOutOfRange,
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
            Error::InvalidSavedState => {
                write!(formatter, "saved state is not a noise_wear pairing key")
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
            Error::Protobuf(error) => write!(formatter, "malformed message: {error}"),
            Error::MissingField { field } => write!(formatter, "message has no {field}"),
            Error::ValueOutOfRange { field, value } => {
                write!(formatter, "{field} {value} is out of range")
            }
            Error::UnexpectedRequest { cmd } => {
                write!(formatter, "expected a response but got request {cmd}")
            }
            Error::UnexpectedCmd { expected, actual } => {
                write!(formatter, "expected command {expected} but got {actual}")
            }
            Error::Rejected { code } => write!(formatter, "watch answered {code:?}"),
            Error::MissingPart { sn, total } => {
                write!(formatter, "part {sn} of {total} has not arrived")
            }
            Error::TokenMismatch => {
                write!(
                    formatter,
                    "watch token proof does not match the pairing key"
                )
            }
            Error::TooManyKeys { count } => {
                write!(formatter, "{count} keys exceed the 16 one delete takes")
            }
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch has no characteristic {uuid:#06X}")
            }
            Error::UnexpectedBindState { expected, actual } => {
                write!(
                    formatter,
                    "expected bind state {expected:?} but got {actual:?}"
                )
            }
            Error::BindDeclined { decision } => {
                write!(
                    formatter,
                    "watch answered the bind request with {decision:?}"
                )
            }
            Error::ClockOutOfRange => write!(formatter, "phone clock is outside 1970 to 2106"),
        }
    }
}

impl std::error::Error for Error {}

impl From<protobuf::Error> for Error {
    fn from(error: protobuf::Error) -> Self {
        Error::Protobuf(error)
    }
}

impl From<ryeex_family::Error> for Error {
    fn from(error: ryeex_family::Error) -> Self {
        match error {
            ryeex_family::Error::PacketTooShort { length } => Error::PacketTooShort { length },
            ryeex_family::Error::TooManyPackets { count } => Error::TooManyPackets { count },
            ryeex_family::Error::PacketNumberOutOfRange { number, total } => {
                Error::PacketNumberOutOfRange { number, total }
            }
            ryeex_family::Error::PayloadTooShort { length } => Error::PayloadTooShort { length },
            ryeex_family::Error::ChecksumMismatch { declared, computed } => {
                Error::ChecksumMismatch { declared, computed }
            }
            ryeex_family::Error::Protobuf(error) => Error::Protobuf(error),
            ryeex_family::Error::ValueOutOfRange { field, value } => {
                Error::ValueOutOfRange { field, value }
            }
        }
    }
}
