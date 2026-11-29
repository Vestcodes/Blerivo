use super::{
    Error, HealthDataType, HealthQuery, HealthReply, HistoryDay, LongFrame, decode_health_reply,
    decode_health_size, decode_sleep, health_size_request, health_sync_start_request,
    health_sync_stop_request,
};
use crate::readings::Sample;
use crate::session::SessionError;
use crate::time::UtcOffset;

const FIRST_SEQUENCE: u16 = 2;
const FROM_THE_FIRST_ITEM: u16 = 0;
const TODAY: u8 = 0;

/// Stored days of sleep the sync pulls after today's, while the watch says more are pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlierDays(u8);

impl EarlierDays {
    pub const fn new(days: u8) -> Self {
        EarlierDays(days)
    }
}

/// The v3 health sync of sleep, the one record type whose readings have documented units and times.
pub(super) struct HealthSync {
    offset: UtcOffset,
    earlier_days: EarlierDays,
    sequence: u16,
    stage: Stage,
}

/// Each day is one start and one stop; `u8` counts the earlier days up to this one, so today is 0.
#[derive(Clone, Copy)]
enum Stage {
    Sizing,
    Receiving(u8),
    Closing(u8),
    Done,
}

impl HealthSync {
    pub(super) fn new(offset: UtcOffset, earlier_days: EarlierDays) -> Self {
        HealthSync {
            offset,
            earlier_days,
            sequence: FIRST_SEQUENCE,
            stage: Stage::Sizing,
        }
    }

    /// The request in flight, none once the sync is done.
    pub(super) fn request(&self) -> Option<LongFrame> {
        match self.stage {
            Stage::Sizing => Some(health_size_request(self.sequence)),
            Stage::Receiving(day) => Some(health_sync_start_request(
                sleep_query(day),
                FROM_THE_FIRST_ITEM,
                self.sequence,
            )),
            Stage::Closing(day) => Some(health_sync_stop_request(sleep_query(day), self.sequence)),
            Stage::Done => None,
        }
    }

    /// The samples of the reply to the request in flight, or `None` for a frame that answers another request.
    pub(super) fn take(&mut self, reply: &LongFrame) -> Result<Option<Vec<Sample>>, SessionError> {
        let answered = self
            .request()
            .is_some_and(|request| answers(&request, reply));
        answered.then(|| self.advance(reply)).transpose()
    }

    fn advance(&mut self, reply: &LongFrame) -> Result<Vec<Sample>, SessionError> {
        let (samples, next) = match self.stage {
            Stage::Sizing => {
                decode_health_size(&reply.payload)?;
                (Vec::new(), Stage::Receiving(TODAY))
            }
            Stage::Receiving(day) => (self.night_samples(&reply.payload)?, Stage::Closing(day)),
            Stage::Closing(day) => (Vec::new(), self.stage_after(day, &reply.payload)?),
            Stage::Done => (Vec::new(), Stage::Done),
        };
        self.stage = next;
        self.sequence = next_sequence(self.sequence);
        Ok(samples)
    }

    /// A record with no bytes after its header is a day without a night.
    fn night_samples(&self, payload: &[u8]) -> Result<Vec<Sample>, SessionError> {
        match decode_health_reply(payload)? {
            HealthReply::Record(record) if record.bytes.is_empty() => Ok(Vec::new()),
            HealthReply::Record(record) => Ok(decode_sleep(&record.bytes)?.samples(self.offset)?),
            HealthReply::Stopped { .. } => Err(Error::HealthReplyOutOfStep.into()),
        }
    }

    fn stage_after(&self, day: u8, payload: &[u8]) -> Result<Stage, Error> {
        match decode_health_reply(payload)? {
            HealthReply::Stopped {
                more_days_pending: true,
                ..
            } if day < self.earlier_days.0 => Ok(Stage::Receiving(day + 1)),
            HealthReply::Stopped { .. } => Ok(Stage::Done),
            HealthReply::Record(_) => Err(Error::HealthReplyOutOfStep),
        }
    }
}

/// Today first, then the next stored day each time the watch says one is pending.
fn sleep_query(day: u8) -> HealthQuery {
    let day = match day {
        TODAY => HistoryDay::Today,
        _ => HistoryDay::Earlier,
    };
    HealthQuery {
        data_type: HealthDataType::Sleep,
        day,
    }
}

/// A reply carries the command and sequence of its request.
fn answers(request: &LongFrame, reply: &LongFrame) -> bool {
    (reply.command, reply.sequence) == (request.command, request.sequence)
}

/// The vendor counts sequences up and skips 0.
fn next_sequence(sequence: u16) -> u16 {
    sequence.checked_add(1).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const RECORD_HEADER: [u8; 14] = [
        0x00, 0x07, 0x01, 0x00, 0x00, 0x03, 0x00, 0x28, 0x00, 0x2E, 0x00, 0x00, 0x00, 0x00,
    ];
    const MORE_DAYS_PENDING: [u8; 14] = [
        0x01, 0x07, 0x01, 0x00, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    ];
    const NO_MORE_DAYS: [u8; 14] = [
        0x01, 0x07, 0x01, 0x00, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];

    fn reply(command: u16, sequence: u16, payload: &[u8]) -> LongFrame {
        LongFrame {
            command,
            sequence,
            payload: payload.to_vec(),
        }
    }

    fn sized_sync(earlier_days: u8) -> HealthSync {
        let mut sync = HealthSync::new(INDIA, EarlierDays::new(earlier_days));
        let _ = sync.take(&reply(0x0005, 2, &[0x00, 0x10, 0x00, 0x00, 0x00]));
        sync
    }

    fn closing_sync(earlier_days: u8) -> HealthSync {
        let mut sync = sized_sync(earlier_days);
        let _ = sync.take(&reply(0x0004, 3, &RECORD_HEADER));
        sync
    }

    fn error_of<T>(result: Result<T, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn ignores_a_reply_with_another_sequence() {
        let mut sync = HealthSync::new(INDIA, EarlierDays::new(1));

        assert_eq!(
            sync.take(&reply(0x0005, 3, &[0x00, 0x10, 0x00, 0x00, 0x00]))
                .ok(),
            Some(None)
        );
    }

    #[test]
    fn surfaces_a_failed_size_reply() {
        let mut sync = HealthSync::new(INDIA, EarlierDays::new(1));

        assert_eq!(
            error_of(sync.take(&reply(0x0005, 2, &[0x00, 0x10, 0x00, 0x00, 0x03]))),
            Some(Error::HealthSizeFailed { error_code: 3 })
        );
    }

    #[test]
    fn reads_a_record_without_bytes_as_a_day_without_a_night() {
        let mut sync = sized_sync(1);

        assert_eq!(
            sync.take(&reply(0x0004, 3, &RECORD_HEADER)).ok(),
            Some(Some(Vec::new()))
        );
    }

    #[test]
    fn rejects_a_stop_reply_to_the_start() {
        let mut sync = sized_sync(1);

        assert_eq!(
            error_of(sync.take(&reply(0x0004, 3, &NO_MORE_DAYS))),
            Some(Error::HealthReplyOutOfStep)
        );
    }

    #[test]
    fn rejects_a_record_reply_to_the_stop() {
        let mut sync = closing_sync(1);

        assert_eq!(
            error_of(sync.take(&reply(0x0004, 4, &RECORD_HEADER))),
            Some(Error::HealthReplyOutOfStep)
        );
    }

    #[test]
    fn ends_after_the_earlier_days_asked_for_though_more_are_pending() {
        let mut sync = closing_sync(0);
        let _ = sync.take(&reply(0x0004, 4, &MORE_DAYS_PENDING));

        assert_eq!(sync.request(), None);
    }

    #[test]
    fn counts_the_sequence_past_u16_max_to_1() {
        assert_eq!(next_sequence(u16::MAX), 1);
    }
}
