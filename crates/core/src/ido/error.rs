use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    PayloadTooShort { length: usize, needed: usize },
    InvalidRecordLength { length: usize, record_length: usize },
    UnknownBindResult { code: u8 },
    AuthRejected { code: u8 },
    HealthSizeFailed { error_code: u8 },
    UnknownHealthOperation { operation: u8 },
    UnsupportedRecordVersion { version: u8 },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(
                    formatter,
                    "payload of {length} bytes does not fit a short frame"
                )
            }
            Error::PayloadTooShort { length, needed } => {
                write!(
                    formatter,
                    "payload of {length} bytes is shorter than {needed}"
                )
            }
            Error::InvalidRecordLength {
                length,
                record_length,
            } => write!(
                formatter,
                "{length} bytes are not whole {record_length}-byte items"
            ),
            Error::UnknownBindResult { code } => {
                write!(formatter, "bind result {code} is not documented")
            }
            Error::AuthRejected { code } => {
                write!(formatter, "watch rejected the bind answer with code {code}")
            }
            Error::HealthSizeFailed { error_code } => {
                write!(
                    formatter,
                    "watch could not size its health data: error {error_code}"
                )
            }
            Error::UnknownHealthOperation { operation } => {
                write!(
                    formatter,
                    "health reply operation {operation} is not documented"
                )
            }
            Error::UnsupportedRecordVersion { version } => {
                write!(formatter, "record version {version:#04x} has no byte map")
            }
        }
    }
}

impl std::error::Error for Error {}
