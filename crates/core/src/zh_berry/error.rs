use std::fmt;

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
        }
    }
}

impl std::error::Error for Error {}
