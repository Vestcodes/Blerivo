use super::Error;
use super::bcd::decode_date_time;
use crate::time::LocalDateTime;

const RECORD_HEADER_LENGTH: usize = 9;
const END_OF_HISTORY: u8 = 0xFF;

/// The whole records of one history notification; `is_last` when it ended with `[command ff]` or held no record.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryBatch<T> {
    pub records: Vec<T>,
    pub is_last: bool,
}

/// Back-to-back `[command][record id u16][BCD local time][VALUES bytes]` records, closed by `[command ff]`.
pub fn decode_history<const VALUES: usize, T>(
    notification: &[u8],
    command: u8,
    decode_record: impl Fn(LocalDateTime, [u8; VALUES]) -> Result<T, Error>,
) -> Result<HistoryBatch<T>, Error> {
    let mut records = Vec::new();
    let mut rest = notification;
    while let Some((header, values, tail)) = split_record::<VALUES>(rest) {
        records.push(decode_record(record_time(*header, command)?, *values)?);
        rest = tail;
    }
    let is_last = records.is_empty() || ends_history(rest, command, RECORD_HEADER_LENGTH + VALUES)?;
    Ok(HistoryBatch { records, is_last })
}

fn split_record<const VALUES: usize>(
    bytes: &[u8],
) -> Option<(&[u8; RECORD_HEADER_LENGTH], &[u8; VALUES], &[u8])> {
    let (header, rest) = bytes.split_first_chunk::<RECORD_HEADER_LENGTH>()?;
    let (values, rest) = rest.split_first_chunk::<VALUES>()?;
    Some((header, values, rest))
}

fn record_time(header: [u8; RECORD_HEADER_LENGTH], command: u8) -> Result<LocalDateTime, Error> {
    let [actual, _record_id_low, _record_id_high, time @ ..] = header;
    if actual != command {
        return Err(Error::UnexpectedCommand {
            expected: command,
            actual,
        });
    }
    decode_date_time(time)
}

fn ends_history(rest: &[u8], command: u8, record_length: usize) -> Result<bool, Error> {
    match rest {
        [] => Ok(false),
        [marker, END_OF_HISTORY] if *marker == command => Ok(true),
        _ => Err(Error::TruncatedRecord {
            length: rest.len(),
            record_length,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOT: u8 = 0x55;
    const FIRST: [u8; 10] = [SPOT, 0x04, 0x00, 0x26, 0x11, 0x29, 0x08, 0x15, 0x30, 0x48];
    const SECOND: [u8; 10] = [SPOT, 0x05, 0x00, 0x26, 0x11, 0x29, 0x08, 0x20, 0x00, 0x49];

    fn reading(at: LocalDateTime, [value]: [u8; 1]) -> Result<(LocalDateTime, u8), Error> {
        Ok((at, value))
    }

    fn at(minute: u8, second: u8) -> LocalDateTime {
        LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 8,
            minute,
            second,
        }
    }

    #[test]
    fn decodes_back_to_back_records() {
        let notification = [FIRST, SECOND].concat();

        assert_eq!(
            decode_history(&notification, SPOT, reading).map(|batch| batch.records),
            Ok(vec![(at(15, 30), 0x48), (at(20, 0), 0x49)])
        );
    }

    #[test]
    fn closes_the_history_on_a_trailing_end_marker() {
        let notification = [&FIRST[..], &[SPOT, END_OF_HISTORY]].concat();

        assert_eq!(
            decode_history(&notification, SPOT, reading).map(|batch| batch.is_last),
            Ok(true)
        );
    }

    #[test]
    fn keeps_the_history_open_without_the_marker() {
        assert_eq!(
            decode_history(&FIRST, SPOT, reading).map(|batch| batch.is_last),
            Ok(false)
        );
    }

    #[test]
    fn closes_the_history_on_a_notification_without_a_whole_record() {
        assert_eq!(
            decode_history(&FIRST[..9], SPOT, reading).map(|batch| batch.is_last),
            Ok(true)
        );
    }

    #[test]
    fn rejects_a_record_of_another_command() {
        assert_eq!(
            decode_history(&FIRST, 0x56, reading),
            Err(Error::UnexpectedCommand {
                expected: 0x56,
                actual: SPOT
            })
        );
    }

    #[test]
    fn rejects_bytes_that_are_neither_a_record_nor_the_end_marker() {
        let notification = [&FIRST[..], &[SPOT, 0x06]].concat();

        assert_eq!(
            decode_history(&notification, SPOT, reading),
            Err(Error::TruncatedRecord {
                length: 2,
                record_length: 10
            })
        );
    }
}
