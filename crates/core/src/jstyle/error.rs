use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    UnexpectedCommand { expected: u8, actual: u8 },
    ReplyTooShort { length: usize, minimum: usize },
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
        }
    }
}

impl std::error::Error for Error {}
