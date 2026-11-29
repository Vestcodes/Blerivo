use std::collections::VecDeque;

use super::features::{SPO2, STRESS};
use super::history::midnight;
use super::{
    Command, Error, FeatureBits, HeartRateBlockSync, HeartRateFormat, MinuteSync, SleepSync,
    Spo2BlockSync, Spo2Format, StepSync, StressSync, heart_rate_block_samples,
    heart_rate_history_request, minute_samples, sleep_history_request, sleep_samples,
    spo2_block_samples, spo2_history_request, step_history_request, step_samples,
    stress_block_samples, stress_history_request,
};
use crate::readings::{HeartRateSample, InstantOutOfRange, Sample, Spo2Sample};
use crate::session::SessionError;
use crate::time::{LocalDate, UtcOffset};

/// The vendor app's history order, limited to records with a documented time and unit: workouts, legacy b3 sleep
/// (no reply layout) and e6 heart rate (no slot length) are left out.
pub(super) struct HistorySync {
    offset: UtcOffset,
    queries: VecDeque<Query>,
}

struct Query {
    command: Command,
    reply: Reply,
}

enum Reply {
    StepHours(StepSync),
    Sleep(SleepSync),
    HeartRateBlocks(HeartRateBlockSync),
    HeartRateMinutes(MinuteSync<HeartRateSample>),
    Spo2Blocks(Spo2BlockSync),
    Spo2Minutes(MinuteSync<Spo2Sample>),
    Stress(StressSync),
}

impl HistorySync {
    /// Every request starts at 00:00 on `since`, as the vendor app asks.
    pub(super) fn new(features: &FeatureBits, since: LocalDate, offset: UtcOffset) -> Self {
        let queries = [
            Some(step_query(features, since)),
            sleep_query(features, since),
            heart_rate_query(features, since),
            spo2_query(features, since),
            stress_query(features, since),
        ]
        .into_iter()
        .flatten()
        .collect();
        HistorySync { offset, queries }
    }

    pub(super) fn current_request(&self) -> Option<&Command> {
        self.queries.front().map(|query| &query.command)
    }

    /// The samples once the current reply ends, `None` while it runs or for a frame that is not part of it.
    pub(super) fn take(&mut self, frame: &[u8]) -> Result<Option<Vec<Sample>>, SessionError> {
        let Some(query) = self.queries.front_mut() else {
            return Ok(None);
        };
        let samples = query.reply.push(frame, self.offset)?;
        if samples.is_some() {
            self.queries.pop_front();
        }
        Ok(samples)
    }
}

fn step_query(features: &FeatureBits, since: LocalDate) -> Query {
    Query {
        command: step_history_request(features, since),
        reply: Reply::StepHours(StepSync::new(features)),
    }
}

/// Legacy b3 sleep has no documented reply, so it is not fetched.
fn sleep_query(features: &FeatureBits, since: LocalDate) -> Option<Query> {
    let sync = SleepSync::new(features).ok()?;
    Some(Query {
        command: sleep_history_request(features, since),
        reply: Reply::Sleep(sync),
    })
}

/// e6 records carry no slot length and the replies to e6 ea are not documented, so only f7 replies are fetched.
fn heart_rate_query(features: &FeatureBits, since: LocalDate) -> Option<Query> {
    let reply = match HeartRateFormat::from(features) {
        HeartRateFormat::F7Blocks => Reply::HeartRateBlocks(HeartRateBlockSync::new(features)),
        HeartRateFormat::F7PerMinute => Reply::HeartRateMinutes(MinuteSync::default()),
        HeartRateFormat::E6Records | HeartRateFormat::E6PerMinute => return None,
    };
    Some(Query {
        command: heart_rate_history_request(features, midnight(since)),
        reply,
    })
}

fn spo2_query(features: &FeatureBits, since: LocalDate) -> Option<Query> {
    features.has(SPO2).then(|| Query {
        command: spo2_history_request(features, midnight(since)),
        reply: spo2_reply(features),
    })
}

fn stress_query(features: &FeatureBits, since: LocalDate) -> Option<Query> {
    features.has(STRESS).then(|| Query {
        command: stress_history_request(features, midnight(since)),
        reply: Reply::Stress(StressSync::new(features)),
    })
}

fn spo2_reply(features: &FeatureBits) -> Reply {
    match Spo2Format::from(features) {
        Spo2Format::Blocks => Reply::Spo2Blocks(Spo2BlockSync::new(features)),
        Spo2Format::PerMinute => Reply::Spo2Minutes(MinuteSync::default()),
    }
}

impl Reply {
    fn push(
        &mut self,
        frame: &[u8],
        offset: UtcOffset,
    ) -> Result<Option<Vec<Sample>>, SessionError> {
        match self {
            Reply::StepHours(sync) => ended(sync.push(frame), |hours| step_samples(&hours, offset)),
            Reply::Sleep(sync) => ended(sync.push(frame), |nights| sleep_samples(&nights, offset)),
            Reply::HeartRateBlocks(sync) => ended(sync.push(frame), |blocks| {
                heart_rate_block_samples(&blocks, offset)
            }),
            Reply::HeartRateMinutes(sync) => {
                ended(sync.push(frame), |days| minute_samples(&days, offset))
            }
            Reply::Spo2Blocks(sync) => ended(sync.push(frame), |blocks| {
                spo2_block_samples(&blocks, offset)
            }),
            Reply::Spo2Minutes(sync) => {
                ended(sync.push(frame), |days| minute_samples(&days, offset))
            }
            Reply::Stress(sync) => ended(sync.push(frame), |blocks| {
                stress_block_samples(&blocks, offset)
            }),
        }
    }
}

/// A frame the collector calls unexpected belongs to another exchange, such as a live push, and is skipped.
fn ended<T>(
    pushed: Result<Option<T>, Error>,
    samples: impl FnOnce(T) -> Result<Vec<Sample>, InstantOutOfRange>,
) -> Result<Option<Vec<Sample>>, SessionError> {
    match pushed {
        Ok(Some(records)) => Ok(Some(samples(records)?)),
        Ok(None) | Err(Error::UnexpectedFrame { .. }) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::time::UnixSeconds;
    use crate::yc_ute::features::{EB_STEPS_AND_EC_SLEEP, F7_HEART_RATE, PER_MINUTE_VITALS};

    const NOVEMBER_28_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 28,
    };
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const B2_END: [u8; 2] = [0xB2, 0xFD];
    const SPO2_BLOCK: [u8; 20] = [
        0x34, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x02, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF, 0xFF, 0x61, 0x62,
    ];

    fn sync(features: &[crate::yc_ute::FeatureBit]) -> HistorySync {
        HistorySync::new(&FeatureBits::with(features), NOVEMBER_28_2026, INDIA)
    }

    /// Answers each request with the frame given for it and records the request.
    fn requests_answered_by(history: &mut HistorySync, replies: &[&[u8]]) -> Vec<Command> {
        let mut requests = Vec::new();
        for reply in replies {
            requests.extend(history.current_request().cloned());
            let _ = history.take(reply);
        }
        requests
    }

    #[test]
    fn plans_only_steps_for_an_e6_watch_without_spo2() {
        let mut history = sync(&[]);
        let _ = history.take(&B2_END);

        assert_eq!(history.current_request(), None);
    }

    #[test]
    fn asks_eb_steps_then_ec_sleep_then_per_minute_heart_rate_and_spo2() {
        let mut history = sync(&[
            EB_STEPS_AND_EC_SLEEP,
            F7_HEART_RATE,
            PER_MINUTE_VITALS,
            SPO2,
        ]);

        assert_eq!(
            requests_answered_by(
                &mut history,
                &[
                    &[0xEB, 0x02, 0xFD],
                    &[0xEC, 0x03],
                    &[0xF7, 0xED, 0x00],
                    &[0x34, 0xED, 0x00]
                ]
            ),
            vec![
                Command::bulk(vec![0xEB, 0x02, 0xFA]),
                Command::main(vec![0xEC, 0x01]),
                Command::main(vec![0xF7, 0xEA]),
                Command::bulk(vec![0x34, 0xEA]),
            ]
        );
    }

    #[test]
    fn asks_stress_with_44_fa_after_spo2() {
        let mut history = sync(&[SPO2, STRESS]);
        let requests = requests_answered_by(
            &mut history,
            &[
                &B2_END,
                &[0x34, 0xFA, 0xFD, 0x00],
                &[0x44, 0xFA, 0xFD, 0x00],
            ],
        );

        assert_eq!(requests.last(), Some(&Command::main(vec![0x44, 0xFA])));
    }

    #[test]
    fn skips_stress_without_its_feature_bit() {
        let mut history = sync(&[]);
        let _ = history.take(&B2_END);

        assert_eq!(history.current_request(), None);
    }

    #[test]
    fn fails_when_the_spo2_end_frame_disagrees_with_its_blocks() {
        let mut history = sync(&[SPO2]);
        let _ = history.take(&B2_END);
        let _ = history.take(&SPO2_BLOCK);
        let error = history.take(&[0x34, 0xFA, 0xFD, 0xFB]).err();

        assert_eq!(
            error.and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::ChecksumMismatch {
                expected: 0xFB,
                actual: 0xFA
            })
        );
    }

    #[test]
    fn turns_per_minute_heart_rate_into_one_minute_samples() {
        let mut history = sync(&[F7_HEART_RATE, PER_MINUTE_VITALS]);
        let _ = history.take(&B2_END);
        let _ = history.take(&[
            0xF7, 0xEA, 0x00, 0x01, 0x00, 0x01, 0x07, 0xEA, 0x0B, 0x1C, 0x00, 0x48,
        ]);

        assert_eq!(
            history.take(&[0xF7, 0xED, 0xB2]).ok(),
            Some(Some(vec![Sample {
                start: UnixSeconds(1_795_804_260),
                end: UnixSeconds(1_795_804_320),
                measurement: Measurement::HeartRate { bpm: 72 },
            }]))
        );
    }
}
