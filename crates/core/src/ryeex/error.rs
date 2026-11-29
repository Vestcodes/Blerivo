use std::fmt;

use super::{AckCode, BindAck, ResponseCode};
use crate::session::Characteristic;
use crate::{protobuf, ryeex_family};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PacketTooShort {
        length: usize,
    },
    CommandLength {
        length: usize,
    },
    AckLength {
        length: usize,
    },
    UnknownAckCode {
        code: u8,
    },
    LossWithoutNumbers,
    UnknownControlType {
        packet_type: u8,
    },
    NotDataTransfer {
        kind: u8,
    },
    EmptyTransfer,
    TooManyPackets {
        count: usize,
    },
    PacketNumberOutOfRange {
        number: u16,
        total: u16,
    },
    TransferRefused {
        code: AckCode,
    },
    PayloadTooShort {
        length: usize,
    },
    ChecksumMismatch {
        declared: u16,
        computed: u16,
    },
    TokenLength {
        length: usize,
    },
    RegisterAnswerMismatch,
    TickTooShort {
        length: usize,
    },
    LoginRejected,
    MissingField {
        field: &'static str,
    },
    UnexpectedRequest {
        cmd: u32,
    },
    UnexpectedCmd {
        expected: u32,
        actual: u32,
    },
    SessionMismatch {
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
    PropertyCount {
        expected: usize,
        actual: usize,
    },
    InvalidDate {
        text: String,
    },
    Protobuf(protobuf::Error),
    ValueOutOfRange {
        field: &'static str,
        value: u64,
    },
    InvalidSavedState,
    MissingCharacteristic(Characteristic),
    /// The status says unbound though the app holds a token: the watch was reset or bound elsewhere.
    WatchUnbound,
    /// The status says bound though the app holds no token: the vendor app stops a new bind here.
    AlreadyBound,
    BindDeclined(BindAck),
    ClockOutOfRange,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PacketTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a packet")
            }
            Error::CommandLength { length } => {
                write!(formatter, "cmd packet has {length} bytes, not 6 or 8")
            }
            Error::AckLength { length } => write!(
                formatter,
                "ack has {length} bytes, not an even count from 4 to 20"
            ),
            Error::UnknownAckCode { code } => {
                write!(formatter, "ack code {code:#04x} is above 05")
            }
            Error::LossWithoutNumbers => write!(formatter, "loss ack lists no packet numbers"),
            Error::UnknownControlType { packet_type } => {
                write!(
                    formatter,
                    "control packet type {packet_type:#04x} is unknown"
                )
            }
            Error::NotDataTransfer { kind } => {
                write!(formatter, "cmd type {kind:#04x} is not a data transfer")
            }
            Error::EmptyTransfer => write!(formatter, "cmd packet announces no data packets"),
            Error::TooManyPackets { count } => {
                write!(formatter, "{count} packets do not fit a u16 count")
            }
            Error::PacketNumberOutOfRange { number, total } => {
                write!(formatter, "packet number {number} is outside 1 to {total}")
            }
            Error::TransferRefused { code } => {
                write!(formatter, "watch refused the transfer with {code:?}")
            }
            Error::PayloadTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a checksum")
            }
            Error::ChecksumMismatch { declared, computed } => write!(
                formatter,
                "payload checksum {declared:#06x} does not match {computed:#06x}"
            ),
            Error::TokenLength { length } => {
                write!(formatter, "token has {length} bytes instead of 12")
            }
            Error::RegisterAnswerMismatch => {
                write!(formatter, "register answer does not open to the token")
            }
            Error::TickTooShort { length } => {
                write!(formatter, "login tick has {length} bytes, fewer than 4")
            }
            Error::LoginRejected => write!(formatter, "login ack does not open to the ack word"),
            Error::MissingField { field } => write!(formatter, "message has no {field}"),
            Error::UnexpectedRequest { cmd } => {
                write!(formatter, "expected a response but got request {cmd}")
            }
            Error::UnexpectedCmd { expected, actual } => {
                write!(formatter, "expected command {expected} but got {actual}")
            }
            Error::SessionMismatch { expected, actual } => {
                write!(formatter, "expected session {expected} but got {actual}")
            }
            Error::Rejected { code } => write!(formatter, "watch answered {code:?}"),
            Error::MissingPart { sn, total } => {
                write!(formatter, "part {sn} of {total} has not arrived")
            }
            Error::PropertyCount { expected, actual } => {
                write!(
                    formatter,
                    "expected {expected} property values but got {actual}"
                )
            }
            Error::InvalidDate { text } => write!(formatter, "date {text:?} is not yyyyMMdd"),
            Error::Protobuf(error) => write!(formatter, "malformed message: {error}"),
            Error::ValueOutOfRange { field, value } => {
                write!(formatter, "{field} {value} is out of range")
            }
            Error::InvalidSavedState => write!(formatter, "saved state is not a ryeex token"),
            Error::MissingCharacteristic(characteristic) => write!(
                formatter,
                "watch lacks characteristic {:032X} of service {:032X}",
                characteristic.uuid.0, characteristic.service.0
            ),
            Error::WatchUnbound => write!(formatter, "watch is no longer bound to the token"),
            Error::AlreadyBound => write!(formatter, "watch is already bound"),
            Error::BindDeclined(ack) => {
                write!(formatter, "bind was not confirmed on the watch: {ack:?}")
            }
            Error::ClockOutOfRange => write!(formatter, "time is outside the watch clock range"),
        }
    }
}

impl std::error::Error for Error {}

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

impl From<protobuf::Error> for Error {
    fn from(error: protobuf::Error) -> Self {
        Error::Protobuf(error)
    }
}
