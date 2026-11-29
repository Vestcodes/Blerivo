use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    UnexpectedFrame { frame: Vec<u8> },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnexpectedFrame { frame } => {
                write!(
                    formatter,
                    "frame {} is not part of this exchange",
                    hex(frame)
                )
            }
        }
    }
}

impl std::error::Error for Error {}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_an_unexpected_frame_in_hex() {
        let error = Error::UnexpectedFrame {
            frame: vec![0xF7, 0x03, 0x0A],
        };

        assert_eq!(
            error.to_string(),
            "frame f7030a is not part of this exchange"
        );
    }
}
