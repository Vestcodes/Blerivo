use super::report::Report;
use super::stored::{BloodPressureReading, Spo2Reading, TemperatureReading};
use crate::readings::{InstantOutOfRange, Sample};
use crate::time::UtcOffset;

type InstantSample<R> = fn(&R, UtcOffset) -> Result<Sample, InstantOutOfRange>;

/// The samples of a pushed report; the reports not listed here carry no readings.
pub(super) fn report_samples(
    report: &Report,
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    match report {
        Report::Steps(day) => day.samples(offset),
        Report::Sleep(night) => night.samples(offset),
        Report::HeartRate(day) => day.samples(offset),
        Report::BloodPressure(readings) => {
            instant_samples(readings, offset, BloodPressureReading::sample)
        }
        Report::Spo2(readings) => instant_samples(readings, offset, Spo2Reading::sample),
        Report::Temperature(readings) => {
            instant_samples(readings, offset, TemperatureReading::sample)
        }
        Report::Stress(readings) => readings
            .iter()
            .filter_map(|reading| reading.sample(offset))
            .collect(),
        Report::DeviceAnswer(_)
        | Report::OneKeyHeartRate { .. }
        | Report::BasicParameters(_)
        | Report::Bind(_)
        | Report::WatchUnbound
        | Report::SettingResult(_)
        | Report::SyncStatus { .. }
        | Report::SyncComplete => Ok(Vec::new()),
    }
}

fn instant_samples<R>(
    readings: &[R],
    offset: UtcOffset,
    sample: InstantSample<R>,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    readings
        .iter()
        .map(|reading| sample(reading, offset))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::time::{LocalDateTime, UnixSeconds};

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026_08_00: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 8,
        minute: 0,
        second: 0,
    };

    #[test]
    fn turns_every_stored_reading_of_a_report_into_a_sample() {
        let report = Report::Spo2(vec![
            Spo2Reading {
                at: NOVEMBER_29_2026_08_00,
                percent: 97,
            },
            Spo2Reading {
                at: LocalDateTime {
                    minute: 15,
                    ..NOVEMBER_29_2026_08_00
                },
                percent: 95,
            },
        ]);

        assert_eq!(
            report_samples(&report, INDIA),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_919_400),
                    end: UnixSeconds(1_795_919_400),
                    measurement: Measurement::OxygenSaturation { percent: 97 },
                },
                Sample {
                    start: UnixSeconds(1_795_920_300),
                    end: UnixSeconds(1_795_920_300),
                    measurement: Measurement::OxygenSaturation { percent: 95 },
                },
            ])
        );
    }
}
