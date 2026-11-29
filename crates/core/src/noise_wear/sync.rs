use std::collections::VecDeque;

use super::message::Request as Command;
use super::{
    BlockKey, Error, activity_samples, decode_brief, decode_health_result, delete_fitness_data,
    fetch_fitness_brief, fetch_health_data,
};
use crate::readings::Sample;
use crate::session::SessionError;
use crate::time::UtcOffset;

/// The vendor app's health pass: the brief, each health block in its order, then deleting the blocks read.
/// Sport blocks hold workouts, which this sync leaves on the watch.
pub(super) struct HealthSync {
    offset: UtcOffset,
    fetch: Fetch,
}

enum Fetch {
    Brief,
    Block {
        current: BlockKey,
        pending: VecDeque<BlockKey>,
        read: Vec<BlockKey>,
    },
    Delete(Vec<BlockKey>),
    Done,
}

impl HealthSync {
    /// `offset` places every record, as their zones do not say whether daylight saving applied.
    pub(super) fn new(offset: UtcOffset) -> Self {
        HealthSync {
            offset,
            fetch: Fetch::Brief,
        }
    }

    /// The next command, or `None` once the pass is done.
    pub(super) fn command(&self) -> Result<Option<Command>, Error> {
        match &self.fetch {
            Fetch::Brief => Ok(Some(fetch_fitness_brief())),
            Fetch::Block { current, .. } => Ok(Some(fetch_health_data(current))),
            Fetch::Delete(read) => delete_fitness_data(read).map(Some),
            Fetch::Done => Ok(None),
        }
    }

    /// The samples in the answer to the current command; a block the watch refuses is skipped and not deleted.
    pub(super) fn take(
        &mut self,
        answer: Result<Vec<u8>, Error>,
    ) -> Result<Vec<Sample>, SessionError> {
        let fetch = std::mem::replace(&mut self.fetch, Fetch::Done);
        let (samples, next) = match fetch {
            Fetch::Brief => (Vec::new(), after_brief(&answer?)?),
            Fetch::Block {
                current,
                pending,
                read,
            } => self.take_block(current, pending, read, answer)?,
            Fetch::Delete(_) => (answer.map(|_| Vec::new())?, Fetch::Done),
            Fetch::Done => (Vec::new(), Fetch::Done),
        };
        self.fetch = next;
        Ok(samples)
    }

    fn take_block(
        &self,
        current: BlockKey,
        pending: VecDeque<BlockKey>,
        mut read: Vec<BlockKey>,
        answer: Result<Vec<u8>, Error>,
    ) -> Result<(Vec<Sample>, Fetch), SessionError> {
        let samples = match answer {
            Ok(value) => {
                read.push(current);
                health_samples(&value, self.offset)?
            }
            Err(Error::Rejected { .. }) => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        Ok((samples, next_block(pending, read)))
    }
}

fn after_brief(value: &[u8]) -> Result<Fetch, Error> {
    let brief = decode_brief(value)?;
    Ok(next_block(brief.health.into(), Vec::new()))
}

fn next_block(mut pending: VecDeque<BlockKey>, read: Vec<BlockKey>) -> Fetch {
    match pending.pop_front() {
        Some(current) => Fetch::Block {
            current,
            pending,
            read,
        },
        None => delete(read),
    }
}

/// An empty delete is never sent: the facts do not say what the watch does with one.
fn delete(read: Vec<BlockKey>) -> Fetch {
    if read.is_empty() {
        Fetch::Done
    } else {
        Fetch::Delete(read)
    }
}

fn health_samples(value: &[u8], offset: UtcOffset) -> Result<Vec<Sample>, SessionError> {
    let mut samples = Vec::new();
    for activity in decode_health_result(value)? {
        samples.extend(activity_samples(&activity, offset)?);
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise_wear::{Cmd, ResponseCode};
    use crate::readings::Measurement;
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const BRIEF_H1_H2_S1: &str = "0a0268310a02683212027331";
    const STEPS_AT_MIDNIGHT_IN_INDIA: &str =
        "0a280a120a0c417369612f4b6f6c6b61746110b0b50210a8bbacd806520c08ac02109601180018641832";
    const MIDNIGHT_IN_INDIA: u32 = 1_795_890_600;
    const NOT_FOUND: Error = Error::Rejected {
        code: ResponseCode::NotFound,
    };

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn after(answers: Vec<Result<Vec<u8>, Error>>) -> HealthSync {
        let mut sync = HealthSync::new(INDIA);
        for answer in answers {
            let _ = sync.take(answer);
        }
        sync
    }

    fn step_sample(start: u32, steps: u32) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(start + 300),
            measurement: Measurement::StepCount(steps),
        }
    }

    #[test]
    fn asks_for_the_brief_first() {
        assert_eq!(
            HealthSync::new(INDIA).command(),
            Ok(Some(Command {
                cmd: Cmd::FETCH_FITNESS_BRIEF,
                body: Vec::new(),
            }))
        );
    }

    #[test]
    fn fetches_the_first_health_block_the_brief_lists() {
        assert_eq!(
            after(vec![Ok(hex(BRIEF_H1_H2_S1))]).command(),
            Ok(Some(Command {
                cmd: Cmd::FETCH_HEALTH_DATA,
                body: hex("0a026831"),
            }))
        );
    }

    #[test]
    fn leaves_sport_blocks_on_the_watch() {
        assert_eq!(after(vec![Ok(hex("12027331"))]).command(), Ok(None));
    }

    #[test]
    fn deletes_only_the_blocks_the_watch_gave() {
        let sync = after(vec![
            Ok(hex(BRIEF_H1_H2_S1)),
            Ok(Vec::new()),
            Err(NOT_FOUND),
        ]);

        assert_eq!(
            sync.command(),
            Ok(Some(Command {
                cmd: Cmd::DELETE_FITNESS_DATA,
                body: hex("0a026831"),
            }))
        );
    }

    #[test]
    fn finishes_once_the_watch_confirms_the_delete() {
        let sync = after(vec![
            Ok(hex(BRIEF_H1_H2_S1)),
            Ok(Vec::new()),
            Ok(Vec::new()),
            Ok(Vec::new()),
        ]);

        assert_eq!(sync.command(), Ok(None));
    }

    #[test]
    fn turns_a_health_block_into_samples() {
        let mut sync = after(vec![Ok(hex(BRIEF_H1_H2_S1))]);

        assert_eq!(
            sync.take(Ok(hex(STEPS_AT_MIDNIGHT_IN_INDIA))).ok(),
            Some(vec![
                step_sample(MIDNIGHT_IN_INDIA, 0),
                step_sample(MIDNIGHT_IN_INDIA + 300, 100),
                step_sample(MIDNIGHT_IN_INDIA + 600, 50),
            ])
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_brief() {
        assert!(HealthSync::new(INDIA).take(Err(NOT_FOUND)).is_err());
    }

    #[test]
    fn fails_on_a_malformed_health_block() {
        let mut sync = after(vec![Ok(hex(BRIEF_H1_H2_S1))]);

        assert!(sync.take(Ok(vec![0x0A, 0x05])).is_err());
    }
}
