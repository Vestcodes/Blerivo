use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    UnexpectedCommand { expected: u8, actual: u8 },
    ReplyTooShort { length: usize, minimum: usize },
    InvalidBcd { byte: u8 },
    YearOutOfRange { year: u16 },
    UtcOffsetOutOfRange { minutes: i16 },
    TruncatedRecord { length: usize, record_length: usize },
    SleepSampleCountOutOfRange { count: u8 },
    DeleteNotDocumented { command: u8 },
    MissingCharacteristic { uuid: u16 },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(formatter, "payload of {length} bytes exceeds 14")
            }
            Error::UnexpectedCommand { expected, actual } => write!(
                formatter,
                "expected command {expected:#04x} but found {actual:#04x}"
            ),
            Error::ReplyTooShort { length, minimum } => {
                write!(
                    formatter,
                    "reply of {length} bytes is shorter than {minimum}"
                )
            }
            Error::InvalidBcd { byte } => write!(formatter, "{byte:#04x} is not two BCD digits"),
            Error::YearOutOfRange { year } => {
                write!(formatter, "year {year} is outside 2000 to 2099")
            }
            Error::UtcOffsetOutOfRange { minutes } => {
                write!(
                    formatter,
                    "UTC offset of {minutes} minutes does not fit 15 bits"
                )
            }
            Error::TruncatedRecord {
                length,
                record_length,
            } => write!(
                formatter,
                "{length} trailing bytes are neither a {record_length}-byte record nor the end marker"
            ),
            Error::SleepSampleCountOutOfRange { count } => {
                write!(formatter, "sleep record counts {count} of its 24 values")
            }
            Error::DeleteNotDocumented { command } => {
                write!(
                    formatter,
                    "no delete is documented for history {command:#04x}"
                )
            }
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch has no {uuid:04X} characteristic")
            }
        }
    }
}

impl std::error::Error for Error {}
