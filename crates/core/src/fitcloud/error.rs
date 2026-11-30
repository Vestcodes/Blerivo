use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong {
        length: usize,
    },
    MissingHeader,
    FrameTooShort {
        length: usize,
    },
    LengthMismatch {
        declared: usize,
        actual: usize,
    },
    ChecksumMismatch {
        declared: u16,
        computed: u16,
    },
    MalformedAck,
    PacketTooShort {
        length: usize,
    },
    ValueOverrun {
        key: u8,
        declared: usize,
        available: usize,
    },
    UnexpectedPacket {
        command: u8,
        key: u8,
    },
    ValueTooShort {
        length: usize,
        minimum: usize,
    },
    ValueOutOfRange {
        field: &'static str,
        value: u32,
    },
    Rejected {
        status: u8,
    },
    NotDeviceInfo {
        sub_type: u8,
    },
    InvalidRecordLength {
        length: usize,
        record_length: usize,
    },
    TransferNotStarted,
    TransferLengthMismatch {
        declared: u32,
        received: usize,
    },
    MissingCharacteristic {
        uuid: u16,
    },
    FrameRefused {
        sequence: u16,
    },
    TemperatureFailed {
        status: u8,
    },
    EcgStartFailed {
        status: u8,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(formatter, "payload of {length} bytes does not fit a frame")
            }
            Error::MissingHeader => write!(formatter, "frame does not start with AB"),
            Error::FrameTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a frame header")
            }
            Error::LengthMismatch { declared, actual } => {
                write!(
                    formatter,
                    "frame declares {declared} bytes but has {actual}"
                )
            }
            Error::ChecksumMismatch { declared, computed } => write!(
                formatter,
                "frame checksum {declared:#06x} does not match {computed:#06x}"
            ),
            Error::MalformedAck => write!(formatter, "ACK frame carries a length or checksum"),
            Error::PacketTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a packet")
            }
            Error::ValueOverrun {
                key,
                declared,
                available,
            } => write!(
                formatter,
                "key {key:#04x} declares {declared} value bytes but {available} remain"
            ),
            Error::UnexpectedPacket { command, key } => {
                write!(
                    formatter,
                    "packet {command:02x}/{key:02x} is not the one expected"
                )
            }
            Error::ValueTooShort { length, minimum } => {
                write!(
                    formatter,
                    "value of {length} bytes is shorter than {minimum}"
                )
            }
            Error::ValueOutOfRange { field, value } => {
                write!(formatter, "{field} {value} does not fit its bits")
            }
            Error::Rejected { status } => {
                write!(formatter, "watch rejected the request with status {status}")
            }
            Error::NotDeviceInfo { sub_type } => write!(
                formatter,
                "config reply starts with {sub_type:#04x}, not device info"
            ),
            Error::InvalidRecordLength {
                length,
                record_length,
            } => write!(
                formatter,
                "{length} bytes are not whole {record_length}-byte records"
            ),
            Error::TransferNotStarted => {
                write!(formatter, "history data arrived before the transfer start")
            }
            Error::TransferLengthMismatch { declared, received } => write!(
                formatter,
                "transfer declares {declared} bytes but {received} arrived"
            ),
            Error::MissingCharacteristic { uuid } => {
                write!(
                    formatter,
                    "watch lacks characteristic {uuid:04X} in service 01FF"
                )
            }
            Error::FrameRefused { sequence } => {
                write!(formatter, "watch refused frame {sequence} on every attempt")
            }
            Error::TemperatureFailed { status } => {
                write!(
                    formatter,
                    "watch failed the temperature measurement with status {status}"
                )
            }
            Error::EcgStartFailed { status } => {
                write!(formatter, "watch did not start the ECG, status {status}")
            }
        }
    }
}

impl std::error::Error for Error {}
