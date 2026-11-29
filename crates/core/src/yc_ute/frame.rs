use super::Error;
use crate::time::{LocalDate, LocalDateTime};

const YEAR_LENGTH: usize = 2;
pub(super) const DATE_LENGTH: usize = 4;

/// The write characteristic a command goes to; its replies come back on the paired notify characteristic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Writes to 000033F1, answered on 000033F2.
    Main,
    /// Writes to 000034F1, answered on 000034F2.
    Bulk,
}

/// A raw frame with no header or checksum: byte 0 is the command, byte 1 usually the sub-command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub channel: Channel,
    pub bytes: Vec<u8>,
}

impl Command {
    pub(super) fn main(bytes: Vec<u8>) -> Self {
        Command {
            channel: Channel::Main,
            bytes,
        }
    }

    pub(super) fn bulk(bytes: Vec<u8>) -> Self {
        Command {
            channel: Channel::Bulk,
            bytes,
        }
    }
}

pub(super) fn unexpected(frame: &[u8]) -> Error {
    Error::UnexpectedFrame {
        frame: frame.to_vec(),
    }
}

pub(super) fn require_length(frame: &[u8], minimum: usize) -> Result<(), Error> {
    if frame.len() < minimum {
        return Err(Error::FrameTooShort {
            length: frame.len(),
            minimum,
        });
    }
    Ok(())
}

pub(super) fn u16_at(frame: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([frame[offset], frame[offset + 1]])
}

pub(super) fn u24_at(frame: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([0, frame[offset], frame[offset + 1], frame[offset + 2]])
}

pub(super) fn u32_at(frame: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        frame[offset],
        frame[offset + 1],
        frame[offset + 2],
        frame[offset + 3],
    ])
}

/// yyyy (u16) MM dd.
pub(super) fn date_at(frame: &[u8], offset: usize) -> LocalDate {
    let month = offset + YEAR_LENGTH;
    LocalDate {
        year: u16_at(frame, offset),
        month: frame[month],
        day: frame[month + 1],
    }
}

/// yyyy (u16) MM dd HH mm ss.
pub(super) fn date_time_at(frame: &[u8], offset: usize) -> LocalDateTime {
    let date = date_at(frame, offset);
    let hour = offset + DATE_LENGTH;
    LocalDateTime {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: frame[hour],
        minute: frame[hour + 1],
        second: frame[hour + 2],
    }
}
