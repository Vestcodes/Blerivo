use std::fmt;

use crate::protobuf;

/// Failures in the shared sub-messages; each protocol folds them into its own error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Protobuf(protobuf::Error),
    MissingField { field: &'static str },
    ValueOutOfRange { field: &'static str, value: u64 },
    OddSeriesLength { field: &'static str, length: usize },
    EcgRefused { respond: u64 },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Protobuf(error) => write!(formatter, "malformed SEWear: {error}"),
            Error::MissingField { field } => write!(formatter, "message has no {field}"),
            Error::ValueOutOfRange { field, value } => {
                write!(formatter, "{field} {value} is out of range")
            }
            Error::OddSeriesLength { field, length } => {
                write!(
                    formatter,
                    "{field} has {length} bytes, not whole u16 values"
                )
            }
            Error::EcgRefused { respond } => {
                write!(formatter, "watch refused the ECG with answer {respond}")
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
