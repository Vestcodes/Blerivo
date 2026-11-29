use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    PayloadTooShort { length: usize, needed: usize },
    UnknownBindResult { code: u8 },
    AuthRejected { code: u8 },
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
            Error::UnknownBindResult { code } => {
                write!(formatter, "bind result {code} is not documented")
            }
            Error::AuthRejected { code } => {
                write!(formatter, "watch rejected the bind answer with code {code}")
            }
        }
    }
}

impl std::error::Error for Error {}
