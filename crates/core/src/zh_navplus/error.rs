use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    MissingHeader,
    FrameTooShort { length: usize },
    LengthMismatch { declared: usize, actual: usize },
    ValueLengthMismatch { declared: usize, actual: usize },
    ChecksumMismatch { declared: u32, computed: u32 },
    ContinuationWithoutStart,
    UnknownChecksumMode { mode: u8 },
    YearOutOfRange { year: u16 },
    UtcOffsetOutOfRange { minutes: i16 },
    ValueTooShort { length: usize, minimum: usize },
    UnknownBindAnswer { kind: u8, result: u8 },
    UnsupportedReport { command: u8, key: u8 },
    InvalidDate { year: u16, month: u8, day: u8 },
    MissingCharacteristic { uuid: u16 },
    BindRefused,
    NotBound,
    InvalidSavedState,
    FitnessIdsLength { length: usize },
    CommandTooLong { packets: usize },
    SportRecordTooShort { length: usize, minimum: usize },
    WorkoutEndsBeforeItStarts,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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
            Error::ValueLengthMismatch { declared, actual } => {
                write!(
                    formatter,
                    "value declares {declared} bytes but has {actual}"
                )
            }
            Error::ChecksumMismatch { declared, computed } => write!(
                formatter,
                "frame checksum {declared:#x} does not match {computed:#x}"
            ),
            Error::ContinuationWithoutStart => {
                write!(formatter, "continuation chunk arrived before a frame start")
            }
            Error::UnknownChecksumMode { mode } => {
                write!(formatter, "checksum mode {mode} is not 0 or 1")
            }
            Error::YearOutOfRange { year } => {
                write!(formatter, "year {year} is outside 2000 to 2063")
            }
            Error::UtcOffsetOutOfRange { minutes } => {
                write!(
                    formatter,
                    "UTC offset of {minutes} minutes does not fit a signed byte of quarter hours"
                )
            }
            Error::ValueTooShort { length, minimum } => {
                write!(
                    formatter,
                    "value of {length} bytes is shorter than {minimum}"
                )
            }
            Error::UnknownBindAnswer { kind, result } => {
                write!(
                    formatter,
                    "bind answer type {kind} result {result} is not documented"
                )
            }
            Error::UnsupportedReport { command, key } => {
                write!(formatter, "report {command:#04x}/{key:#04x} is not decoded")
            }
            Error::InvalidDate { year, month, day } => {
                write!(formatter, "{year}-{month:02}-{day:02} is not a report date")
            }
            Error::MissingCharacteristic { uuid } => {
                write!(formatter, "watch has no {uuid:04X} characteristic")
            }
            Error::BindRefused => write!(formatter, "wearer refused the bind on the watch"),
            Error::NotBound => write!(formatter, "watch is no longer bound to this phone"),
            Error::InvalidSavedState => write!(formatter, "saved state is not a zh navplus bind"),
            Error::FitnessIdsLength { length } => {
                write!(
                    formatter,
                    "{length} bytes of workout ids are not whole 7-byte ids"
                )
            }
            Error::CommandTooLong { packets } => {
                write!(
                    formatter,
                    "command needs {packets} packets, at most 255 fit"
                )
            }
            Error::SportRecordTooShort { length, minimum } => {
                write!(
                    formatter,
                    "sport record of {length} bytes is shorter than {minimum}"
                )
            }
            Error::WorkoutEndsBeforeItStarts => {
                write!(formatter, "workout report ends before it starts")
            }
        }
    }
}

impl std::error::Error for Error {}
