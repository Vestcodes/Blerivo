use std::collections::VecDeque;

use super::{
    BlockKey, Error, HealthRecord, Request as Command, decode_brief, decode_health_results,
    fetch_brief, fetch_health_file, finalize_upload, health_samples,
};
use crate::readings::{InstantOutOfRange, Sample};
use crate::session::SessionError;
use crate::time::UtcOffset;

/// The vendor app's health pass: the brief, each health file it lists, then the finalize that deletes them.
pub(super) struct HealthSync {
    offset: UtcOffset,
    fetch: Fetch,
}

enum Fetch {
    Brief,
    Files {
        unread: VecDeque<BlockKey>,
        read: Vec<BlockKey>,
    },
    Finalize(Vec<BlockKey>),
    Done,
}

impl HealthSync {
    /// Every file's day is placed at `offset`, the offset in force now.
    pub(super) fn new(offset: UtcOffset) -> Self {
        HealthSync {
            offset,
            fetch: Fetch::Brief,
        }
    }

    /// The query for the current fetch, or `None` once the pass is over; a brief without health files ends it.
    pub(super) fn query(&self) -> Option<Command> {
        match &self.fetch {
            Fetch::Brief => Some(fetch_brief()),
            Fetch::Files { unread, .. } => unread.front().map(fetch_health_file),
            Fetch::Finalize(read) => Some(finalize_upload(read)),
            Fetch::Done => None,
        }
    }

    /// The samples of the reply to the current query.
    pub(super) fn take(&mut self, value: &[u8]) -> Result<Vec<Sample>, SessionError> {
        let fetch = std::mem::replace(&mut self.fetch, Fetch::Done);
        let (next, samples) = match fetch {
            Fetch::Brief => (files_listed(value)?, Vec::new()),
            Fetch::Files { unread, read } => {
                let samples = self.samples(&decode_health_results(value)?)?;
                (after_file(unread, read), samples)
            }
            Fetch::Finalize(_) | Fetch::Done => (Fetch::Done, Vec::new()),
        };
        self.fetch = next;
        Ok(samples)
    }

    fn samples(&self, records: &[HealthRecord]) -> Result<Vec<Sample>, InstantOutOfRange> {
        records
            .iter()
            .map(|record| health_samples(record, self.offset))
            .collect::<Result<Vec<_>, _>>()
            .map(|samples| samples.concat())
    }
}

/// Sport files are left on the watch, as workouts are out of scope.
fn files_listed(brief: &[u8]) -> Result<Fetch, Error> {
    Ok(Fetch::Files {
        unread: decode_brief(brief)?.health.into(),
        read: Vec::new(),
    })
}

fn after_file(mut unread: VecDeque<BlockKey>, mut read: Vec<BlockKey>) -> Fetch {
    read.extend(unread.pop_front());
    match unread.is_empty() {
        true => Fetch::Finalize(read),
        false => Fetch::Files { unread, read },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::ryeex::{Channel, Cmd};
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const MIDNIGHT_IN_INDIA: u32 = 1_795_890_600;
    const BRIEF_H1_H2_S1: &str = "0a0268310a02683212027331";
    const STEPS: &str =
        "0a2612240a0c417369612f4b6f6c6b6174611a08323032363131323920ac02289601300030643032";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn rc4_command(cmd: Cmd, body: &str) -> Command {
        Command {
            cmd,
            channel: Channel::Rc4,
            body: hex(body),
        }
    }

    fn after(replies: &[&str]) -> HealthSync {
        let mut sync = HealthSync::new(INDIA);
        for reply in replies {
            let _ = sync.take(&hex(reply));
        }
        sync
    }

    fn steps(start: u32, count: u32) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + 300),
            measurement: Measurement::StepCount(count),
        }
    }

    #[test]
    fn asks_for_the_brief_first() {
        assert_eq!(
            after(&[]).query(),
            Some(rc4_command(Cmd::DEV_RESULT_BRIEF, ""))
        );
    }

    #[test]
    fn asks_for_the_first_health_file_the_brief_lists() {
        assert_eq!(
            after(&[BRIEF_H1_H2_S1]).query(),
            Some(rc4_command(Cmd::DEV_RESULT_HEALTH_DATA, "0a026831"))
        );
    }

    #[test]
    fn ends_when_the_brief_lists_no_health_file() {
        assert_eq!(after(&["12027331"]).query(), None);
    }

    #[test]
    fn asks_for_the_next_health_file_after_one_is_read() {
        assert_eq!(
            after(&[BRIEF_H1_H2_S1, STEPS]).query(),
            Some(rc4_command(Cmd::DEV_RESULT_HEALTH_DATA, "0a026832"))
        );
    }

    #[test]
    fn deletes_every_file_read_once_the_last_is_in() {
        assert_eq!(
            after(&[BRIEF_H1_H2_S1, STEPS, STEPS]).query(),
            Some(rc4_command(
                Cmd::APP_UPLOAD_DATA_FINALIZE,
                "0a060a02683110010a060a0268321001"
            ))
        );
    }

    #[test]
    fn ends_once_the_watch_takes_the_finalize() {
        assert_eq!(after(&["0a026831", STEPS, ""]).query(), None);
    }

    #[test]
    fn turns_a_health_file_into_samples() {
        let mut sync = after(&["0a026831"]);

        assert_eq!(
            sync.take(&hex(STEPS)).ok(),
            Some(vec![
                steps(MIDNIGHT_IN_INDIA, 0),
                steps(MIDNIGHT_IN_INDIA + 300, 100),
                steps(MIDNIGHT_IN_INDIA + 600, 50),
            ])
        );
    }

    #[test]
    fn fails_on_a_malformed_health_file() {
        let mut sync = after(&["0a026831"]);

        assert!(sync.take(&hex("0a05")).is_err());
    }
}
