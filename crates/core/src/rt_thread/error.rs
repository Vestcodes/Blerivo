use std::fmt;

use super::DeviceProperty;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    PayloadTooLong { length: usize },
    ChecksumMismatch { declared: u16, computed: u16 },
    MissingTail,
    LengthBelowOverhead { length: usize },
    PacketTooShort { length: usize },
    UnsupportedTransport { proto: u8 },
    MissingServiceName,
    MissingReturnValue { length: usize },
    ArgumentTooShort { length: usize, minimum: usize },
    TextNotUtf8,
    UbjsonTruncated,
    UbjsonUnknownMarker { marker: u8 },
    UbjsonNegativeLength { length: i64 },
    UbjsonTypeWithoutCount,
    UbjsonTrailingBytes { count: usize },
    UbjsonTooDeep,
    InvalidJson,
    MissingMember { name: &'static str },
    MemberOutOfRange { name: &'static str },
    MissingCharacteristic { uuid: u16 },
    ServiceNotFound,
    MissingProperty(DeviceProperty),
    InvalidProperty(DeviceProperty),
    FirmwareTooOld { version: String },
    MessageRefused,
    InstantOutOfRange,
    InvalidSavedState,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PayloadTooLong { length } => {
                write!(formatter, "payload of {length} bytes does not fit a frame")
            }
            Error::ChecksumMismatch { declared, computed } => write!(
                formatter,
                "frame checksum {declared:#06x} does not match {computed:#06x}"
            ),
            Error::MissingTail => write!(formatter, "frame does not end with CF"),
            Error::LengthBelowOverhead { length } => {
                write!(
                    formatter,
                    "frame length {length} is shorter than its overhead"
                )
            }
            Error::PacketTooShort { length } => {
                write!(formatter, "{length} bytes are too short for a D2D packet")
            }
            Error::UnsupportedTransport { proto } => {
                write!(formatter, "transport type {proto:#04x} is not D2D")
            }
            Error::MissingServiceName => write!(formatter, "service call has no name terminator"),
            Error::MissingReturnValue { length } => {
                write!(
                    formatter,
                    "ffi result of {length} bytes has no u32 return value"
                )
            }
            Error::ArgumentTooShort { length, minimum } => {
                write!(
                    formatter,
                    "ffi argument of {length} bytes is shorter than {minimum}"
                )
            }
            Error::TextNotUtf8 => write!(formatter, "text is not UTF-8"),
            Error::UbjsonTruncated => write!(formatter, "UBJSON value is cut short"),
            Error::UbjsonUnknownMarker { marker } => {
                write!(formatter, "UBJSON marker {marker:#04x} is unknown")
            }
            Error::UbjsonNegativeLength { length } => {
                write!(formatter, "UBJSON length {length} is negative")
            }
            Error::UbjsonTypeWithoutCount => {
                write!(formatter, "UBJSON typed container has no count")
            }
            Error::UbjsonTrailingBytes { count } => {
                write!(formatter, "{count} bytes follow the UBJSON value")
            }
            Error::UbjsonTooDeep => write!(formatter, "UBJSON nests deeper than 64 levels"),
            Error::InvalidJson => write!(formatter, "text is not valid JSON"),
            Error::MissingMember { name } => write!(formatter, "member {name} is missing"),
            Error::MemberOutOfRange { name } => write!(formatter, "member {name} is out of range"),
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch has no {uuid:04X} characteristic")
            }
            Error::ServiceNotFound => write!(formatter, "watch does not offer the service"),
            Error::MissingProperty(property) => {
                write!(formatter, "watch does not know property {property:?}")
            }
            Error::InvalidProperty(property) => {
                write!(formatter, "watch property {property:?} is not usable")
            }
            Error::FirmwareTooOld { version } => write!(
                formatter,
                "firmware {version} takes app messages through ffi msg_recv, which is not laid out"
            ),
            Error::MessageRefused => write!(formatter, "watch app refused a message slice"),
            Error::InstantOutOfRange => {
                write!(formatter, "day is outside the supported time range")
            }
            Error::InvalidSavedState => {
                write!(formatter, "saved state is not an rt-thread sync checkpoint")
            }
        }
    }
}

impl std::error::Error for Error {}
