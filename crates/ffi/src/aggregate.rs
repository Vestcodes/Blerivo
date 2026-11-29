use std::fmt;

use blerivo_core::aggregate;
use blerivo_core::readings as core;

use crate::readings::Sample;

/// One source's samples, labelled however the app names it, such as a watch address or "health-connect".
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SourceSamples {
    pub source: String,
    pub samples: Vec<Sample>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MergedSample {
    pub source: String,
    pub sample: Sample,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum MergeError {
    ReversedSample {
        source: String,
        start_unix_seconds: u32,
        end_unix_seconds: u32,
    },
}

impl fmt::Display for MergeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeError::ReversedSample { source, .. } => {
                write!(formatter, "a sample from {source} ends before it starts")
            }
        }
    }
}

impl std::error::Error for MergeError {}

/// Joins one person's samples into one timeline; earlier sources win where samples of one kind overlap.
#[uniffi::export]
pub fn merge(sources_by_priority: Vec<SourceSamples>) -> Result<Vec<MergedSample>, MergeError> {
    let core_sources: Vec<Vec<core::Sample>> = sources_by_priority
        .iter()
        .map(|source| source.samples.iter().map(|&sample| sample.into()).collect())
        .collect();
    let label = |index: usize| sources_by_priority[index].source.clone();
    match aggregate::merge(&core_sources) {
        Ok(merged) => Ok(merged
            .into_iter()
            .map(|merged| MergedSample {
                source: label(merged.source),
                sample: merged.sample.into(),
            })
            .collect()),
        Err(reversed) => Err(MergeError::ReversedSample {
            source: label(reversed.source),
            start_unix_seconds: reversed.sample.start.0,
            end_unix_seconds: reversed.sample.end.0,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;

    fn steps(start: u32, end: u32, steps: u32) -> Sample {
        Sample {
            start_unix_seconds: start,
            end_unix_seconds: end,
            measurement: Measurement::StepCount { steps },
        }
    }

    fn source(label: &str, samples: Vec<Sample>) -> SourceSamples {
        SourceSamples {
            source: label.to_owned(),
            samples,
        }
    }

    #[test]
    fn labels_each_kept_sample_with_its_source() {
        let watch = steps(0, 300, 50);

        assert_eq!(
            merge(vec![
                source("watch", vec![watch]),
                source("health-connect", vec![steps(0, 3_600, 600)])
            ]),
            Ok(vec![
                MergedSample {
                    source: "watch".to_owned(),
                    sample: watch
                },
                MergedSample {
                    source: "health-connect".to_owned(),
                    sample: steps(300, 3_600, 550)
                },
            ])
        );
    }

    #[test]
    fn names_the_source_of_a_reversed_sample() {
        assert_eq!(
            merge(vec![
                source("watch", vec![]),
                source("apple-health", vec![steps(300, 0, 1)])
            ]),
            Err(MergeError::ReversedSample {
                source: "apple-health".to_owned(),
                start_unix_seconds: 300,
                end_unix_seconds: 0
            })
        );
    }
}
