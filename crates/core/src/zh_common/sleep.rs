use crate::readings::{Measurement, Sample, SleepStage};
use crate::time::UnixSeconds;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SleepSession {
    pub starts_at: UnixSeconds,
    pub ends_at: UnixSeconds,
    pub stages: Vec<SleepSpan>,
}

impl SleepSession {
    /// Each span runs until the next one starts, and the last until the session ends.
    pub fn samples(&self) -> Vec<Sample> {
        let ends = self
            .stages
            .iter()
            .skip(1)
            .map(|span| span.starts_at)
            .chain(std::iter::once(self.ends_at));
        self.stages
            .iter()
            .zip(ends)
            .map(|(span, end)| Sample {
                start: span.starts_at,
                end,
                measurement: Measurement::Sleep(span.stage),
            })
            .collect()
    }
}

/// The vendor does not document the unit of `duration`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSpan {
    pub starts_at: UnixSeconds,
    pub duration: u32,
    pub stage: SleepStage,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_each_sleep_span_where_the_next_begins_and_the_last_at_the_session_end() {
        let session = SleepSession {
            starts_at: UnixSeconds(1_795_900_000),
            ends_at: UnixSeconds(1_795_926_000),
            stages: vec![
                SleepSpan {
                    starts_at: UnixSeconds(1_795_900_000),
                    duration: 60,
                    stage: SleepStage::Light,
                },
                SleepSpan {
                    starts_at: UnixSeconds(1_795_903_600),
                    duration: 30,
                    stage: SleepStage::Deep,
                },
            ],
        };

        assert_eq!(
            session.samples(),
            vec![
                Sample {
                    start: UnixSeconds(1_795_900_000),
                    end: UnixSeconds(1_795_903_600),
                    measurement: Measurement::Sleep(SleepStage::Light),
                },
                Sample {
                    start: UnixSeconds(1_795_903_600),
                    end: UnixSeconds(1_795_926_000),
                    measurement: Measurement::Sleep(SleepStage::Deep),
                },
            ]
        );
    }
}
