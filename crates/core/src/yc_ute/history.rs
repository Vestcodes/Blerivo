use super::features::{DATED_HISTORY, FeatureBit};
use super::frame::{DATE_LENGTH, date_at};
use super::{Error, FeatureBits};
use crate::time::{LocalDate, LocalDateTime};

/// Blocks hold at most twelve readings, the last one stamped at the block's end.
pub(super) const BLOCK_SLOTS: usize = 12;

const XOR_START: usize = 2;
const FIVE_MINUTES: u16 = 5;
const TEN_MINUTES: u16 = 10;

/// Appends the start as yyyy MM dd HH mm when the watch takes one.
pub(super) fn history_request(
    features: &FeatureBits,
    head: &[u8],
    start: LocalDateTime,
) -> Vec<u8> {
    let mut bytes = head.to_vec();
    if features.has(DATED_HISTORY) {
        bytes.extend_from_slice(&start_bytes(start));
    }
    bytes
}

pub(super) fn start_bytes(start: LocalDateTime) -> Vec<u8> {
    let mut bytes = start.year.to_be_bytes().to_vec();
    bytes.extend_from_slice(&[start.month, start.day, start.hour, start.minute]);
    bytes
}

pub(super) fn midnight(date: LocalDate) -> LocalDateTime {
    LocalDateTime {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: 0,
        minute: 0,
        second: 0,
    }
}

/// XOR of every byte from index 2 of each record frame; the end frame carries the expected value.
#[derive(Debug, Default)]
pub(super) struct XorCheck {
    value: u8,
}

impl XorCheck {
    pub(super) fn add(&mut self, frame: &[u8]) {
        self.value = frame
            .iter()
            .skip(XOR_START)
            .fold(self.value, |value, byte| value ^ byte);
    }

    pub(super) fn verify(&self, expected: u8) -> Result<(), Error> {
        if self.value != expected {
            return Err(Error::ChecksumMismatch {
                expected,
                actual: self.value,
            });
        }
        Ok(())
    }
}

/// The hour a block of readings ends at; hour 00 is 24:00 of the day before `date`, the same instant as its 00:00.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockEnd {
    pub date: LocalDate,
    pub hour: u8,
}

impl BlockEnd {
    /// yyyy (u16) MM dd HH.
    pub(super) fn at(frame: &[u8], offset: usize) -> Self {
        let date = date_at(frame, offset);
        BlockEnd {
            date,
            hour: frame[offset + DATE_LENGTH],
        }
    }
}

/// Minutes between the readings of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockStep {
    FiveMinutes,
    TenMinutes,
}

impl BlockStep {
    pub(super) fn five_minutes_with(features: &FeatureBits, bit: FeatureBit) -> Self {
        if features.has(bit) {
            BlockStep::FiveMinutes
        } else {
            BlockStep::TenMinutes
        }
    }

    pub fn minutes(self) -> u16 {
        match self {
            BlockStep::FiveMinutes => FIVE_MINUTES,
            BlockStep::TenMinutes => TEN_MINUTES,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_the_start_minute_with_the_dated_history_bit() {
        let start = LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 6,
            minute: 30,
            second: 59,
        };
        let features = FeatureBits::with(&[DATED_HISTORY]);

        assert_eq!(
            history_request(&features, &[0xF7, 0xFA], start),
            vec![0xF7, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x06, 0x1E]
        );
    }
}
