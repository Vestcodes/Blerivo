use std::fmt;

use super::{CommandId, UploadOutcome, Version};
use crate::protobuf;
use crate::zh_common;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    DataTooLong {
        length: usize,
    },
    UnknownHead {
        head: [u8; 4],
    },
    TooShort {
        what: &'static str,
        length: usize,
        minimum: usize,
    },
    TextTooLong {
        field: &'static str,
        length: usize,
        maximum: usize,
    },
    TextNotAscii {
        field: &'static str,
    },
    UnexpectedPrivateCommand {
        expected: u16,
        actual: u16,
    },
    Protobuf(protobuf::Error),
    UnexpectedCommand {
        expected: CommandId,
        actual: CommandId,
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
    UnalignedSportIds {
        length: usize,
    },
    SportIdCountMismatch {
        ids: usize,
        lengths: usize,
    },
    ChunkWithoutHeader,
    UnsupportedRecord {
        kind: u8,
        version: u8,
    },
    MissingCharacteristic {
        uuid: u16,
    },
    UnsupportedProtocol {
        version: Version,
    },
    BoundToAnotherPhone,
    BindRefused {
        code: u8,
    },
    ClockOutOfRange,
    OddSeriesLength {
        field: &'static str,
        length: usize,
    },
    EcgRefused {
        respond: u64,
    },
    InvalidSavedState,
    UploadFailed {
        outcome: UploadOutcome,
    },
    IncompleteUpload,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::DataTooLong { length } => {
                write!(formatter, "{length} bytes of data do not fit a frame")
            }
            Error::UnknownHead { head } => write!(formatter, "unknown frame head {head:02X?}"),
            Error::TooShort {
                what,
                length,
                minimum,
            } => write!(formatter, "{what} has {length} bytes, fewer than {minimum}"),
            Error::TextTooLong {
                field,
                length,
                maximum,
            } => write!(
                formatter,
                "{field} has {length} characters, more than {maximum}"
            ),
            Error::TextNotAscii { field } => write!(formatter, "{field} is not ASCII"),
            Error::UnexpectedPrivateCommand { expected, actual } => write!(
                formatter,
                "expected a reply to private {expected} but got private {actual}"
            ),
            Error::Protobuf(error) => write!(formatter, "malformed SEWear: {error}"),
            Error::UnexpectedCommand { expected, actual } => write!(
                formatter,
                "expected a reply to command {expected} but got {actual}"
            ),
            Error::DeviceError { code } => write!(formatter, "watch returned error code {code}"),
            Error::MissingField { field } => write!(formatter, "reply has no {field}"),
            Error::ValueOutOfRange { field, value } => {
                write!(formatter, "{field} {value} is out of range")
            }
            Error::UnalignedSportIds { length } => {
                write!(formatter, "{length} bytes of sport ids split a 7-byte id")
            }
            Error::SportIdCountMismatch { ids, lengths } => {
                write!(formatter, "{ids} sport ids but {lengths} lengths")
            }
            Error::ChunkWithoutHeader => write!(formatter, "file chunk arrived before its header"),
            Error::UnsupportedRecord { kind, version } => write!(
                formatter,
                "fitness record kind {kind} version {version} has no known layout"
            ),
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch has no {uuid:04X} characteristic")
            }
            Error::UnsupportedProtocol { version } => write!(
                formatter,
                "watch speaks protocol {}.{}.{}, not 1.0.0",
                version.major, version.minor, version.patch
            ),
            Error::BoundToAnotherPhone => write!(formatter, "watch is bound to another phone"),
            Error::BindRefused { code } => {
                write!(formatter, "watch refused the bind with status {code}")
            }
            Error::ClockOutOfRange => write!(formatter, "phone time is outside 1970 to 2106"),
            Error::OddSeriesLength { field, length } => {
                write!(
                    formatter,
                    "{field} has {length} bytes, not whole u16 values"
                )
            }
            Error::EcgRefused { respond } => {
                write!(formatter, "watch refused the ECG with answer {respond}")
            }
            Error::InvalidSavedState => write!(formatter, "saved state is not a zh berry token"),
            Error::UploadFailed { outcome } => {
                write!(formatter, "watch did not send the daily file: {outcome:?}")
            }
            Error::IncompleteUpload => {
                write!(
                    formatter,
                    "watch reported the daily file sent before all of it arrived"
                )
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

impl From<zh_common::Error> for Error {
    fn from(error: zh_common::Error) -> Self {
        match error {
            zh_common::Error::Protobuf(error) => Error::Protobuf(error),
            zh_common::Error::MissingField { field } => Error::MissingField { field },
            zh_common::Error::ValueOutOfRange { field, value } => {
                Error::ValueOutOfRange { field, value }
            }
            zh_common::Error::OddSeriesLength { field, length } => {
                Error::OddSeriesLength { field, length }
            }
            zh_common::Error::EcgRefused { respond } => Error::EcgRefused { respond },
        }
    }
}
