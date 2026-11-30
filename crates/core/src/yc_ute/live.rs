use super::StepDetail;
use super::StepFormat;
use super::steps::HourSteps;
use crate::readings::{Measurement, Sample, joules_from_calories};
use crate::session::{Clock, LiveMeasurement, LiveSettings, UnsupportedMeasurement};
use crate::time::{LocalDateTime, UtcOffset};

const REALTIME_HEART_RATE_PUSH: [u8; 2] = [0xF7, 0x03];
const HEART_RATE_PUSH_LENGTH: usize = 9;
const HEART_RATE_OFFSET: usize = 8;
/// The vendor states the valid rates of this push only.
const VALID_HEART_RATES: std::ops::RangeInclusive<u8> = 41..=199;

pub(super) fn check_supported(
    settings: LiveSettings,
) -> Result<LiveSettings, UnsupportedMeasurement> {
    match settings.measurement {
        LiveMeasurement::HeartRate | LiveMeasurement::Activity => Ok(settings),
        unsupported => Err(UnsupportedMeasurement(unsupported)),
    }
}

/// A live measurement: what was asked for, the clock that dates its readings and how the watch lays out its steps.
#[derive(Clone, Copy)]
pub(super) struct LiveStream {
    measurement: LiveMeasurement,
    clock: Clock,
    offset: UtcOffset,
    step_format: StepFormat,
}

impl LiveStream {
    pub(super) fn new(settings: LiveSettings, offset: UtcOffset, step_format: StepFormat) -> Self {
        LiveStream {
            measurement: settings.measurement,
            clock: settings.clock,
            offset,
            step_format,
        }
    }

    /// The readings of an unasked push of the measurement; every other frame adds none.
    pub(super) fn take(&self, frame: &[u8]) -> Vec<Sample> {
        match self.measurement {
            LiveMeasurement::HeartRate => self.heart_rate(frame).into_iter().collect(),
            _ => self
                .step_format
                .decode_current_hour(frame)
                .map(|hour| self.hour_so_far(&hour))
                .unwrap_or_default(),
        }
    }

    fn heart_rate(&self, frame: &[u8]) -> Option<Sample> {
        if !frame.starts_with(&REALTIME_HEART_RATE_PUSH) || frame.len() < HEART_RATE_PUSH_LENGTH {
            return None;
        }
        let bpm = frame[HEART_RATE_OFFSET];
        let now = (self.clock)();
        VALID_HEART_RATES.contains(&bpm).then_some(Sample {
            start: now,
            end: now,
            measurement: Measurement::HeartRate { bpm },
        })
    }

    /// The totals of the current hour cover from its start to now.
    fn hour_so_far(&self, hour: &HourSteps) -> Vec<Sample> {
        let hour_start = LocalDateTime {
            year: hour.date.year,
            month: hour.date.month,
            day: hour.date.day,
            hour: hour.hour,
            minute: 0,
            second: 0,
        }
        .instant(self.offset);
        let Some(start) = hour_start else {
            return Vec::new();
        };
        let mut measurements = vec![Measurement::StepCount(u32::from(hour.steps))];
        if let StepDetail::Measured {
            distance_metres,
            calories_cal,
        } = hour.detail
        {
            measurements.push(Measurement::Distance {
                meters: u32::from(distance_metres),
            });
            measurements.push(Measurement::ActiveEnergy {
                joules: joules_from_calories(calories_cal),
            });
        }
        let end = (self.clock)();
        measurements
            .into_iter()
            .map(|measurement| Sample {
                start,
                end,
                measurement,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const LIVE_NOW_SECONDS: u32 = 1_795_928_400;
    const TEN_O_CLOCK_SECONDS: u32 = 1_795_926_600;
    const B2_CURRENT_HOUR: [u8; 8] = [0xB1, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x00, 0x64];
    const B2_RUN_WALK_CURRENT_HOUR: [u8; 18] = [
        0xB1, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x00, 0x64, 0x00, 0x0A, 0x14, 0x0A, 0x00, 0x14, 0x1E,
        0x0A, 0x00, 0x32,
    ];
    const EB_CURRENT_HOUR: [u8; 14] = [
        0xEB, 0x01, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x00, 0x64, 0x03, 0x20, 0x00, 0x05, 0xDC,
    ];
    const UNSET_DATE_CURRENT_HOUR: [u8; 8] = [0xB1, 0x00, 0x09, 0x0B, 0x1D, 0x0A, 0x00, 0x64];

    fn live_clock() -> UnixSeconds {
        UnixSeconds(LIVE_NOW_SECONDS)
    }

    fn stream(measurement: LiveMeasurement, step_format: StepFormat) -> LiveStream {
        let settings = LiveSettings {
            measurement,
            clock: live_clock,
        };
        LiveStream::new(settings, INDIA, step_format)
    }

    fn heart_rate_push(bpm: u8) -> [u8; 9] {
        [0xF7, 0x03, 0x07, 0xEA, 0x0B, 0x1D, 0x0A, 0x1E, bpm]
    }

    fn heart_rate_samples(bpm: u8) -> Vec<Sample> {
        stream(LiveMeasurement::HeartRate, StepFormat::B2).take(&heart_rate_push(bpm))
    }

    fn hour_sample(measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(TEN_O_CLOCK_SECONDS),
            end: live_clock(),
            measurement,
        }
    }

    #[test]
    fn refuses_a_measurement_the_watch_does_not_push() {
        let settings = LiveSettings {
            measurement: LiveMeasurement::Stress,
            clock: live_clock,
        };

        assert_eq!(
            check_supported(settings).err(),
            Some(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }

    #[test]
    fn dates_a_pushed_heart_rate_when_it_arrives() {
        assert_eq!(
            heart_rate_samples(72),
            vec![Sample {
                start: live_clock(),
                end: live_clock(),
                measurement: Measurement::HeartRate { bpm: 72 }
            }]
        );
    }

    #[test]
    fn skips_a_heart_rate_below_the_stated_range() {
        assert_eq!(heart_rate_samples(40), Vec::new());
    }

    #[test]
    fn skips_a_heart_rate_above_the_stated_range() {
        assert_eq!(heart_rate_samples(200), Vec::new());
    }

    #[test]
    fn keeps_a_heart_rate_at_the_edge_of_the_stated_range() {
        assert_eq!(heart_rate_samples(199).len(), 1);
    }

    #[test]
    fn ignores_a_resting_heart_rate_push() {
        let resting = [0xF7, 0x05, 0x07, 0xEA, 0x0B, 0x1D, 0x07, 0x1E, 0x3A];

        assert_eq!(
            stream(LiveMeasurement::HeartRate, StepFormat::B2).take(&resting),
            Vec::new()
        );
    }

    #[test]
    fn counts_the_current_hour_from_its_start_to_now() {
        assert_eq!(
            stream(LiveMeasurement::Activity, StepFormat::B2).take(&B2_CURRENT_HOUR),
            vec![hour_sample(Measurement::StepCount(100))]
        );
    }

    #[test]
    fn counts_the_current_hour_of_a_run_walk_watch_by_its_steps() {
        assert_eq!(
            stream(LiveMeasurement::Activity, StepFormat::B2RunWalk)
                .take(&B2_RUN_WALK_CURRENT_HOUR),
            vec![hour_sample(Measurement::StepCount(100))]
        );
    }

    #[test]
    fn adds_the_distance_and_energy_an_eb_watch_measures() {
        assert_eq!(
            stream(LiveMeasurement::Activity, StepFormat::Eb).take(&EB_CURRENT_HOUR),
            vec![
                hour_sample(Measurement::StepCount(100)),
                hour_sample(Measurement::Distance { meters: 800 }),
                hour_sample(Measurement::ActiveEnergy { joules: 6_276 }),
            ]
        );
    }

    #[test]
    fn ignores_a_current_hour_frame_of_another_layout() {
        assert_eq!(
            stream(LiveMeasurement::Activity, StepFormat::B2).take(&EB_CURRENT_HOUR),
            Vec::new()
        );
    }

    #[test]
    fn ignores_a_b1_current_hour_on_an_eb_watch() {
        assert_eq!(
            stream(LiveMeasurement::Activity, StepFormat::Eb).take(&B2_CURRENT_HOUR),
            Vec::new()
        );
    }

    #[test]
    fn ignores_a_current_hour_with_an_unset_date() {
        assert_eq!(
            stream(LiveMeasurement::Activity, StepFormat::B2).take(&UNSET_DATE_CURRENT_HOUR),
            Vec::new()
        );
    }

    #[test]
    fn ignores_a_heart_rate_push_while_counting_steps() {
        assert_eq!(
            stream(LiveMeasurement::Activity, StepFormat::B2).take(&heart_rate_push(72)),
            Vec::new()
        );
    }
}
