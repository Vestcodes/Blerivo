use super::heart_rate::decode_spot_heart_rate;
use super::history::{History, history_continue_command, history_start_command};
use super::sleep::decode_sleep;
use super::steps::decode_steps;
use super::vitals::{decode_spo2, decode_vitals};
use crate::jstyle::{Error, HistoryBatch, is_reply_to};
use crate::readings::{InstantOutOfRange, Sample};
use crate::session::SessionError;
use crate::time::{LocalDateTime, UtcOffset};

const NOTIFICATIONS_BEFORE_CONTINUE: u8 = 50;

/// The vendor app's order, whose stress and HRV come from the same vitals records.
const SYNC_ORDER: [HistoryRead; 5] = [
    HistoryRead {
        history: History::Steps,
        samples: step_samples,
    },
    HistoryRead {
        history: History::Sleep,
        samples: sleep_samples,
    },
    HistoryRead {
        history: History::SpotHeartRate,
        samples: heart_rate_samples,
    },
    HistoryRead {
        history: History::Spo2,
        samples: spo2_samples,
    },
    HistoryRead {
        history: History::Vitals,
        samples: vitals_samples,
    },
];

/// The phone's local time when the sync runs; the watch keeps its records at the offset its clock was set with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PhoneClock {
    pub(super) now: LocalDateTime,
    pub(super) offset: UtcOffset,
}

/// What follows a notification of the history being read.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Next {
    /// More notifications of the same history are on their way.
    Listen,
    Send(Vec<u8>),
    Finish,
}

pub(super) struct Reply {
    pub(super) samples: Vec<Sample>,
    pub(super) next: Next,
}

/// Each history is read to its end in turn; the watch sends every record it keeps.
pub(super) struct HistorySync {
    clock: PhoneClock,
    pending: &'static [HistoryRead],
    notifications_without_end: u8,
}

/// A history the sync reads and how its notifications become samples.
#[derive(Clone, Copy)]
struct HistoryRead {
    history: History,
    samples: fn(&[u8], UtcOffset) -> Result<SampleBatch, SessionError>,
}

/// The samples of one notification's records and whether it ended its history.
struct SampleBatch {
    samples: Vec<Sample>,
    is_last: bool,
}

impl HistorySync {
    pub(super) fn new(clock: PhoneClock) -> Self {
        HistorySync {
            clock,
            pending: &SYNC_ORDER,
            notifications_without_end: 0,
        }
    }

    pub(super) fn first_request(&self) -> Result<Vec<u8>, Error> {
        history_start_command(SYNC_ORDER[0].history, self.clock.now)
    }

    /// The samples of a notification of the history being read, or `None` for any other notification.
    pub(super) fn take(&mut self, notification: &[u8]) -> Result<Option<Reply>, SessionError> {
        match self.pending.first().copied() {
            Some(read) if is_reply_to(notification, read.history as u8) => {
                self.read(read, notification).map(Some)
            }
            _ => Ok(None),
        }
    }

    fn read(&mut self, read: HistoryRead, notification: &[u8]) -> Result<Reply, SessionError> {
        let batch = (read.samples)(notification, self.clock.offset)?;
        let next = if batch.is_last {
            self.next_history()?
        } else {
            self.listen_or_continue(read.history)?
        };
        Ok(Reply {
            samples: batch.samples,
            next,
        })
    }

    fn next_history(&mut self) -> Result<Next, Error> {
        self.pending = self.pending.get(1..).unwrap_or_default();
        self.notifications_without_end = 0;
        match self.pending.first() {
            Some(read) => Ok(Next::Send(history_start_command(
                read.history,
                self.clock.now,
            )?)),
            None => Ok(Next::Finish),
        }
    }

    /// The vendor app asks for the next batch after 50 notifications without an end marker.
    fn listen_or_continue(&mut self, history: History) -> Result<Next, Error> {
        self.notifications_without_end += 1;
        if self.notifications_without_end < NOTIFICATIONS_BEFORE_CONTINUE {
            return Ok(Next::Listen);
        }
        self.notifications_without_end = 0;
        Ok(Next::Send(history_continue_command(
            history,
            self.clock.now,
        )?))
    }
}

fn step_samples(notification: &[u8], offset: UtcOffset) -> Result<SampleBatch, SessionError> {
    let batch = decode_steps(notification)?;
    Ok(sample_batch(batch, |record| record.samples(offset))?)
}

fn sleep_samples(notification: &[u8], offset: UtcOffset) -> Result<SampleBatch, SessionError> {
    let batch = decode_sleep(notification)?;
    Ok(sample_batch(batch, |record| record.samples(offset))?)
}

fn heart_rate_samples(notification: &[u8], offset: UtcOffset) -> Result<SampleBatch, SessionError> {
    let batch = decode_spot_heart_rate(notification)?;
    Ok(sample_batch(batch, |record| {
        record.sample(offset).map(|sample| vec![sample])
    })?)
}

fn spo2_samples(notification: &[u8], offset: UtcOffset) -> Result<SampleBatch, SessionError> {
    let batch = decode_spo2(notification)?;
    Ok(sample_batch(batch, |record| {
        record.sample(offset).map(|sample| vec![sample])
    })?)
}

fn vitals_samples(notification: &[u8], offset: UtcOffset) -> Result<SampleBatch, SessionError> {
    let batch = decode_vitals(notification)?;
    Ok(sample_batch(batch, |record| record.samples(offset))?)
}

fn sample_batch<T>(
    batch: HistoryBatch<T>,
    samples: impl Fn(&T) -> Result<Vec<Sample>, InstantOutOfRange>,
) -> Result<SampleBatch, InstantOutOfRange> {
    let samples = batch
        .records
        .iter()
        .map(samples)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SampleBatch {
        samples: samples.concat(),
        is_last: batch.is_last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLEEP_AT_23: [u8; 34] = [
        0x53, 0x01, 0x00, 0x26, 0x11, 0x28, 0x23, 0x00, 0x00, 0x01, 0x0A, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF, 0xFF, 0xFF,
    ];
    const STEPS: [u8; 25] = [
        0x52, 0x01, 0x00, 0x26, 0x11, 0x29, 0x08, 0x00, 0x00, 0x23, 0x01, 0xD2, 0x04, 0xC8, 0x00,
        0x14, 0x19, 0x1E, 0x23, 0x28, 0x2D, 0x32, 0x2E, 0x00, 0x00,
    ];
    const STEPS_END: [u8; 2] = [0x52, 0xFF];
    const CLOCK: PhoneClock = PhoneClock {
        now: LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 19,
            minute: 30,
            second: 5,
        },
        offset: UtcOffset { minutes: 330 },
    };

    fn next_after(notifications: &[&[u8]]) -> Option<Next> {
        let mut sync = HistorySync::new(CLOCK);
        notifications
            .iter()
            .map(|notification| sync.take(notification).ok().flatten())
            .last()
            .flatten()
            .map(|reply| reply.next)
    }

    fn steps_without_end(count: usize) -> Vec<&'static [u8]> {
        vec![STEPS.as_slice(); count]
    }

    #[test]
    fn asks_for_the_next_batch_after_50_notifications_without_an_end() {
        assert_eq!(
            next_after(&steps_without_end(50)),
            Some(Next::Send(vec![
                0x52, 0x02, 0x00, 0x00, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x02
            ]))
        );
    }

    #[test]
    fn listens_on_after_49_notifications_without_an_end() {
        assert_eq!(next_after(&steps_without_end(49)), Some(Next::Listen));
    }

    #[test]
    fn counts_50_again_after_asking_for_the_next_batch() {
        assert_eq!(next_after(&steps_without_end(51)), Some(Next::Listen));
    }

    #[test]
    fn counts_each_history_from_zero() {
        let mut notifications = steps_without_end(49);
        notifications.extend([STEPS_END.as_slice(), SLEEP_AT_23.as_slice()]);

        assert_eq!(next_after(&notifications), Some(Next::Listen));
    }

    #[test]
    fn rejects_a_record_whose_time_is_not_bcd() {
        let mut record = STEPS;
        record[4] = 0x1A;
        let error = HistorySync::new(CLOCK)
            .take(&record)
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned());

        assert_eq!(error, Some(Error::InvalidBcd { byte: 0x1A }));
    }
}
