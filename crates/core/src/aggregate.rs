//! Merges one person's samples from several sources into one timeline without counting anything twice.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::mem::{self, Discriminant};
use std::ops::Bound::Excluded;

use crate::readings::{Measurement, Sample};
use crate::time::UnixSeconds;

/// A kept sample and the position of its source in the priority list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergedSample {
    pub source: usize,
    pub sample: Sample,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReversedSample {
    pub source: usize,
    pub sample: Sample,
}

impl fmt::Display for ReversedSample {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a sample from source {} ends before it starts",
            self.source
        )
    }
}

impl std::error::Error for ReversedSample {}

/// Where samples of one kind overlap, the earlier source wins, and within a source the earlier sample.
///
/// A sample keeps only the time no kept sample of its kind covers, and a step count shrinks with that share.
/// A reading at one instant is dropped when a kept sample of its kind covers or repeats that instant.
pub fn merge<S: AsRef<[Sample]>>(
    sources_by_priority: &[S],
) -> Result<Vec<MergedSample>, ReversedSample> {
    let mut coverage: HashMap<Discriminant<Measurement>, Coverage> = HashMap::new();
    let mut merged = Vec::new();
    for (source, samples) in sources_by_priority.iter().enumerate() {
        for &sample in samples.as_ref() {
            if sample.end < sample.start {
                return Err(ReversedSample { source, sample });
            }
            let kind = coverage
                .entry(mem::discriminant(&sample.measurement))
                .or_default();
            merged.extend(
                kind.claim(sample)
                    .into_iter()
                    .map(|sample| MergedSample { source, sample }),
            );
        }
    }
    merged.sort_by_key(|merged| merged.sample.start);
    Ok(merged)
}

/// The time and instants that kept samples of one measurement kind already cover.
#[derive(Default)]
struct Coverage {
    spans: BTreeMap<u32, u32>,
    instants: BTreeSet<u32>,
}

impl Coverage {
    /// The parts of `sample` nothing covers yet, which it now covers.
    fn claim(&mut self, sample: Sample) -> Vec<Sample> {
        if sample.start == sample.end {
            return self.claim_instant(sample);
        }
        self.claim_span(sample)
    }

    fn claim_instant(&mut self, sample: Sample) -> Vec<Sample> {
        let at = sample.start.0;
        if self.spans_cover(at) || self.instants.contains(&at) {
            return Vec::new();
        }
        self.instants.insert(at);
        vec![sample]
    }

    fn claim_span(&mut self, sample: Sample) -> Vec<Sample> {
        let gaps = self.gaps(sample.start.0, sample.end.0);
        self.spans.extend(gaps.iter().copied());
        gaps.into_iter()
            .map(|(start, end)| portion(sample, start, end))
            .collect()
    }

    fn spans_cover(&self, at: u32) -> bool {
        self.spans
            .range(..=at)
            .next_back()
            .is_some_and(|(_, &end)| end > at)
    }

    /// The parts of `[start, end)` that no span covers, in order; spans never overlap each other.
    fn gaps(&self, start: u32, end: u32) -> Vec<(u32, u32)> {
        let reaching_start = self.spans.range(..=start).next_back();
        let starting_inside = self.spans.range((Excluded(start), Excluded(end)));
        let mut gaps = Vec::new();
        let mut cursor = start;
        for (&span_start, &span_end) in reaching_start.into_iter().chain(starting_inside) {
            if span_start > cursor {
                gaps.push((cursor, span_start));
            }
            cursor = cursor.max(span_end);
        }
        if cursor < end {
            gaps.push((cursor, end));
        }
        gaps
    }
}

fn portion(sample: Sample, start: u32, end: u32) -> Sample {
    let kept_share = |total: u32| share(total, end - start, sample.end.0 - sample.start.0);
    let measurement = match sample.measurement {
        Measurement::StepCount(steps) => Measurement::StepCount(kept_share(steps)),
        Measurement::Distance { meters } => Measurement::Distance {
            meters: kept_share(meters),
        },
        Measurement::ActiveEnergy { joules } => Measurement::ActiveEnergy {
            joules: kept_share(joules),
        },
        Measurement::EnergyBurned { joules } => Measurement::EnergyBurned {
            joules: kept_share(joules),
        },
        other => other,
    };
    Sample {
        start: UnixSeconds(start),
        end: UnixSeconds(end),
        measurement,
    }
}

fn share(total: u32, kept_seconds: u32, total_seconds: u32) -> u32 {
    let kept = u64::from(total) * u64::from(kept_seconds) / u64::from(total_seconds);
    u32::try_from(kept).unwrap_or(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::SleepStage;

    fn sample(start: u32, end: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement,
        }
    }

    fn merged(source: usize, sample: Sample) -> MergedSample {
        MergedSample { source, sample }
    }

    const HEART_RATE: Measurement = Measurement::HeartRate { bpm: 70 };

    #[test]
    fn keeps_samples_that_do_not_overlap_in_time_order() {
        let later = sample(300, 600, Measurement::StepCount(20));
        let earlier = sample(0, 300, Measurement::StepCount(10));

        assert_eq!(
            merge(&[vec![later], vec![earlier]]),
            Ok(vec![merged(1, earlier), merged(0, later)])
        );
    }

    #[test]
    fn drops_a_lower_priority_step_slot_that_a_higher_one_covers() {
        let watch = sample(0, 300, Measurement::StepCount(10));
        let phone = sample(0, 300, Measurement::StepCount(12));

        assert_eq!(
            merge(&[vec![watch], vec![phone]]),
            Ok(vec![merged(0, watch)])
        );
    }

    #[test]
    fn keeps_the_steps_of_the_uncovered_share_of_a_lower_priority_bucket() {
        let watch = sample(0, 300, Measurement::StepCount(50));
        let hour = sample(0, 3_600, Measurement::StepCount(600));

        assert_eq!(
            merge(&[vec![watch], vec![hour]]),
            Ok(vec![
                merged(0, watch),
                merged(1, sample(300, 3_600, Measurement::StepCount(550)))
            ])
        );
    }

    #[test]
    fn keeps_the_meters_of_the_uncovered_share_of_a_lower_priority_bucket() {
        let watch = sample(0, 300, Measurement::Distance { meters: 400 });
        let hour = sample(0, 3_600, Measurement::Distance { meters: 1_200 });

        assert_eq!(
            merge(&[vec![watch], vec![hour]]),
            Ok(vec![
                merged(0, watch),
                merged(
                    1,
                    sample(300, 3_600, Measurement::Distance { meters: 1_100 })
                )
            ])
        );
    }

    #[test]
    fn keeps_the_energy_of_the_uncovered_share_of_a_lower_priority_bucket() {
        let watch = sample(0, 300, Measurement::ActiveEnergy { joules: 83680 });
        let hour = sample(0, 3_600, Measurement::ActiveEnergy { joules: 502080 });

        assert_eq!(
            merge(&[vec![watch], vec![hour]]),
            Ok(vec![
                merged(0, watch),
                merged(
                    1,
                    sample(300, 3_600, Measurement::ActiveEnergy { joules: 460240 })
                )
            ])
        );
    }

    #[test]
    fn keeps_the_unstated_energy_of_the_uncovered_share_of_a_lower_priority_bucket() {
        let watch = sample(0, 300, Measurement::EnergyBurned { joules: 83680 });
        let hour = sample(0, 3_600, Measurement::EnergyBurned { joules: 502080 });

        assert_eq!(
            merge(&[vec![watch], vec![hour]]),
            Ok(vec![
                merged(0, watch),
                merged(
                    1,
                    sample(300, 3_600, Measurement::EnergyBurned { joules: 460240 })
                )
            ])
        );
    }

    #[test]
    fn keeps_a_spot_reading_whole_when_a_longer_slot_of_its_kind_is_partly_covered() {
        let watch = sample(
            0,
            300,
            Measurement::RespiratoryRate {
                breaths_per_minute: 14,
            },
        );
        let night = sample(
            0,
            3_600,
            Measurement::RespiratoryRate {
                breaths_per_minute: 16,
            },
        );

        assert_eq!(
            merge(&[vec![watch], vec![night]]),
            Ok(vec![
                merged(0, watch),
                merged(
                    1,
                    sample(
                        300,
                        3_600,
                        Measurement::RespiratoryRate {
                            breaths_per_minute: 16
                        }
                    )
                )
            ])
        );
    }

    #[test]
    fn splits_a_lower_priority_sleep_stage_around_a_higher_priority_one() {
        let light = Measurement::Sleep(SleepStage::Light);
        let deep = sample(200, 400, Measurement::Sleep(SleepStage::Deep));

        assert_eq!(
            merge(&[vec![deep], vec![sample(0, 600, light)]]),
            Ok(vec![
                merged(1, sample(0, 200, light)),
                merged(0, deep),
                merged(1, sample(400, 600, light))
            ])
        );
    }

    #[test]
    fn drops_a_lower_priority_reading_inside_a_higher_priority_slot() {
        let slot = sample(0, 300, HEART_RATE);

        assert_eq!(
            merge(&[vec![slot], vec![sample(120, 120, HEART_RATE)]]),
            Ok(vec![merged(0, slot)])
        );
    }

    #[test]
    fn keeps_a_reading_at_the_end_of_a_slot() {
        let slot = sample(0, 300, HEART_RATE);
        let reading = sample(300, 300, HEART_RATE);

        assert_eq!(
            merge(&[vec![slot], vec![reading]]),
            Ok(vec![merged(0, slot), merged(1, reading)])
        );
    }

    #[test]
    fn drops_a_reading_synced_twice_from_one_source() {
        let reading = sample(
            100,
            100,
            Measurement::BloodPressure {
                systolic_mmhg: 121,
                diastolic_mmhg: 79,
            },
        );

        assert_eq!(
            merge(&[vec![reading, reading]]),
            Ok(vec![merged(0, reading)])
        );
    }

    #[test]
    fn merges_each_measurement_kind_on_its_own() {
        let heart_rate = sample(0, 300, HEART_RATE);
        let steps = sample(0, 300, Measurement::StepCount(10));

        assert_eq!(
            merge(&[vec![heart_rate], vec![steps]]),
            Ok(vec![merged(0, heart_rate), merged(1, steps)])
        );
    }

    #[test]
    fn rejects_a_sample_that_ends_before_it_starts() {
        let reversed = sample(300, 0, HEART_RATE);

        assert_eq!(
            merge(&[vec![], vec![reversed]]),
            Err(ReversedSample {
                source: 1,
                sample: reversed
            })
        );
    }
}
