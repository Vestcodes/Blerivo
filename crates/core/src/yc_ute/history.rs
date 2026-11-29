use super::FeatureBits;
use super::features::DATED_HISTORY;
use crate::time::{LocalDate, LocalDateTime};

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
