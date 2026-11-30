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
    UnknownTemperatureOffsetUnit { code: u16 },
    MissingCharacteristic { uuid: u16 },
    BindFailed,
    AlreadyBound,
    InvalidSavedState,
    BindCodeRequired { digits: u8 },
    BindRefused,
    HealthReplyOutOfStep,
    HealthSyncAborted { status: u8 },
    TimeOutOfRange,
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
            Error::UnknownTemperatureOffsetUnit { code } => {
                write!(
                    formatter,
                    "temperature offset unit {code} is not documented"
                )
            }
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch has no {uuid:04X} characteristic")
            }
            Error::BindFailed => write!(formatter, "watch failed the bind"),
            Error::AlreadyBound => write!(formatter, "watch is already bound"),
            Error::InvalidSavedState => write!(formatter, "saved state is not an ido sync state"),
            Error::BindCodeRequired { digits } => write!(
                formatter,
                "watch wants the {digits}-digit code it shows typed in, which a session cannot ask for"
            ),
            Error::BindRefused => write!(formatter, "the user refused the bind on the watch"),
            Error::HealthReplyOutOfStep => write!(
                formatter,
                "watch answered a health sync start with a stop reply or a stop with data"
            ),
            Error::HealthSyncAborted { status } => {
                write!(
                    formatter,
                    "watch aborted the health transfer with status {status}"
                )
            }
            Error::TimeOutOfRange => write!(formatter, "time does not fit unsigned 32-bit seconds"),
        }
    }
}

impl std::error::Error for Error {}
