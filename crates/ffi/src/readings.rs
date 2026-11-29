use blerivo_core::readings as core;
use blerivo_core::time::UnixSeconds;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SleepStage {
    Awake,
    Light,
    Deep,
    Rem,
    Unknown { code: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Measurement {
    StepCount {
        steps: u32,
    },
    HeartRate {
        bpm: u8,
    },
    Sleep {
        stage: SleepStage,
    },
    OxygenSaturation {
        percent: u8,
    },
    /// Tenths of a degree Celsius.
    SkinTemperature {
        deci_celsius: u16,
    },
    BloodPressure {
        systolic_mmhg: u16,
        diastolic_mmhg: u16,
    },
    /// A vendor's stress score; scales differ between vendors.
    Stress {
        score: u8,
    },
    /// Heart-rate variability in milliseconds; vendors rarely say which measure it is.
    HeartRateVariability {
        milliseconds: u16,
    },
    /// Distance walked or run over the sample's interval, in meters.
    Distance {
        meters: u32,
    },
    /// Active energy burned over the sample's interval, in joules.
    ActiveEnergy {
        joules: u32,
    },
    /// Energy burned over the sample's interval, in joules, where the watch does not say
    /// whether it is active or total energy.
    EnergyBurned {
        joules: u32,
    },
    /// Breaths per minute.
    RespiratoryRate {
        breaths_per_minute: u8,
    },
    /// Heart rate at rest, as the vendor works it out over the day.
    RestingHeartRate {
        bpm: u8,
    },
}

/// One reading over `[start, end)` in seconds since 1970; a reading at one instant has `start == end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Sample {
    pub start_unix_seconds: u32,
    pub end_unix_seconds: u32,
    pub measurement: Measurement,
}

/// An ECG scale as an exact ratio: `microvolts` per `units` raw units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct MicrovoltsPerUnit {
    pub microvolts: u32,
    pub units: u32,
}

/// One single-channel ECG recording; sample `i` was taken `i / sample_rate_hz` seconds after the start.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EcgRecording {
    pub start_unix_seconds: u32,
    pub sample_rate_hz: u16,
    /// The watch's own units, kept as they arrived.
    pub raw_samples: Vec<i32>,
    /// Absent while the watch's scale is not settled.
    pub microvolts_per_unit: Option<MicrovoltsPerUnit>,
}

impl From<core::SleepStage> for SleepStage {
    fn from(stage: core::SleepStage) -> Self {
        match stage {
            core::SleepStage::Awake => SleepStage::Awake,
            core::SleepStage::Light => SleepStage::Light,
            core::SleepStage::Deep => SleepStage::Deep,
            core::SleepStage::Rem => SleepStage::Rem,
            core::SleepStage::Unknown(code) => SleepStage::Unknown { code },
        }
    }
}

impl From<SleepStage> for core::SleepStage {
    fn from(stage: SleepStage) -> Self {
        match stage {
            SleepStage::Awake => core::SleepStage::Awake,
            SleepStage::Light => core::SleepStage::Light,
            SleepStage::Deep => core::SleepStage::Deep,
            SleepStage::Rem => core::SleepStage::Rem,
            SleepStage::Unknown { code } => core::SleepStage::Unknown(code),
        }
    }
}

impl From<core::Measurement> for Measurement {
    fn from(measurement: core::Measurement) -> Self {
        match measurement {
            core::Measurement::StepCount(steps) => Measurement::StepCount { steps },
            core::Measurement::HeartRate { bpm } => Measurement::HeartRate { bpm },
            core::Measurement::Sleep(stage) => Measurement::Sleep {
                stage: stage.into(),
            },
            core::Measurement::OxygenSaturation { percent } => {
                Measurement::OxygenSaturation { percent }
            }
            core::Measurement::SkinTemperature { deci_celsius } => {
                Measurement::SkinTemperature { deci_celsius }
            }
            core::Measurement::BloodPressure {
                systolic_mmhg,
                diastolic_mmhg,
            } => Measurement::BloodPressure {
                systolic_mmhg,
                diastolic_mmhg,
            },
            core::Measurement::Stress { score } => Measurement::Stress { score },
            core::Measurement::HeartRateVariability { milliseconds } => {
                Measurement::HeartRateVariability { milliseconds }
            }
            core::Measurement::Distance { meters } => Measurement::Distance { meters },
            core::Measurement::ActiveEnergy { joules } => Measurement::ActiveEnergy { joules },
            core::Measurement::EnergyBurned { joules } => Measurement::EnergyBurned { joules },
            core::Measurement::RespiratoryRate { breaths_per_minute } => {
                Measurement::RespiratoryRate { breaths_per_minute }
            }
            core::Measurement::RestingHeartRate { bpm } => Measurement::RestingHeartRate { bpm },
        }
    }
}

impl From<Measurement> for core::Measurement {
    fn from(measurement: Measurement) -> Self {
        match measurement {
            Measurement::StepCount { steps } => core::Measurement::StepCount(steps),
            Measurement::HeartRate { bpm } => core::Measurement::HeartRate { bpm },
            Measurement::Sleep { stage } => core::Measurement::Sleep(stage.into()),
            Measurement::OxygenSaturation { percent } => {
                core::Measurement::OxygenSaturation { percent }
            }
            Measurement::SkinTemperature { deci_celsius } => {
                core::Measurement::SkinTemperature { deci_celsius }
            }
            Measurement::BloodPressure {
                systolic_mmhg,
                diastolic_mmhg,
            } => core::Measurement::BloodPressure {
                systolic_mmhg,
                diastolic_mmhg,
            },
            Measurement::Stress { score } => core::Measurement::Stress { score },
            Measurement::HeartRateVariability { milliseconds } => {
                core::Measurement::HeartRateVariability { milliseconds }
            }
            Measurement::Distance { meters } => core::Measurement::Distance { meters },
            Measurement::ActiveEnergy { joules } => core::Measurement::ActiveEnergy { joules },
            Measurement::EnergyBurned { joules } => core::Measurement::EnergyBurned { joules },
            Measurement::RespiratoryRate { breaths_per_minute } => {
                core::Measurement::RespiratoryRate { breaths_per_minute }
            }
            Measurement::RestingHeartRate { bpm } => core::Measurement::RestingHeartRate { bpm },
        }
    }
}

impl From<core::Sample> for Sample {
    fn from(sample: core::Sample) -> Self {
        Sample {
            start_unix_seconds: sample.start.0,
            end_unix_seconds: sample.end.0,
            measurement: sample.measurement.into(),
        }
    }
}

impl From<core::MicrovoltsPerUnit> for MicrovoltsPerUnit {
    fn from(scale: core::MicrovoltsPerUnit) -> Self {
        MicrovoltsPerUnit {
            microvolts: scale.microvolts,
            units: scale.units.get(),
        }
    }
}

impl From<core::EcgRecording> for EcgRecording {
    fn from(recording: core::EcgRecording) -> Self {
        EcgRecording {
            start_unix_seconds: recording.start.0,
            sample_rate_hz: recording.sample_rate_hz,
            raw_samples: recording.raw_samples,
            microvolts_per_unit: recording.microvolts_per_unit.map(MicrovoltsPerUnit::from),
        }
    }
}

impl From<Sample> for core::Sample {
    fn from(sample: Sample) -> Self {
        core::Sample {
            start: UnixSeconds(sample.start_unix_seconds),
            end: UnixSeconds(sample.end_unix_seconds),
            measurement: sample.measurement.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(measurement: Measurement) -> Measurement {
        Measurement::from(core::Measurement::from(measurement))
    }

    #[test]
    fn keeps_a_stress_score_both_ways() {
        let stress = Measurement::Stress { score: 42 };

        assert_eq!(round_trip(stress), stress);
    }

    #[test]
    fn keeps_heart_rate_variability_both_ways() {
        let variability = Measurement::HeartRateVariability { milliseconds: 48 };

        assert_eq!(round_trip(variability), variability);
    }

    #[test]
    fn keeps_a_distance_both_ways() {
        let distance = Measurement::Distance { meters: 1_200 };

        assert_eq!(round_trip(distance), distance);
    }

    #[test]
    fn keeps_active_energy_both_ways() {
        let energy = Measurement::ActiveEnergy { joules: 85 };

        assert_eq!(round_trip(energy), energy);
    }

    #[test]
    fn keeps_energy_burned_both_ways() {
        let energy = Measurement::EnergyBurned { joules: 85 };

        assert_eq!(round_trip(energy), energy);
    }

    #[test]
    fn keeps_a_respiratory_rate_both_ways() {
        let breathing = Measurement::RespiratoryRate {
            breaths_per_minute: 14,
        };

        assert_eq!(round_trip(breathing), breathing);
    }

    #[test]
    fn keeps_a_resting_heart_rate_both_ways() {
        let resting = Measurement::RestingHeartRate { bpm: 58 };

        assert_eq!(round_trip(resting), resting);
    }

    #[test]
    fn hands_over_an_ecg_scale_as_its_ratio() {
        let scale = core::MicrovoltsPerUnit {
            microvolts: 100,
            units: std::num::NonZeroU32::new(15).expect("15 is not zero"),
        };

        assert_eq!(
            MicrovoltsPerUnit::from(scale),
            MicrovoltsPerUnit {
                microvolts: 100,
                units: 15
            }
        );
    }

    #[test]
    fn keeps_an_undocumented_sleep_stage_code_both_ways() {
        let sample = Sample {
            start_unix_seconds: 0,
            end_unix_seconds: 600,
            measurement: Measurement::Sleep {
                stage: SleepStage::Unknown { code: 7 },
            },
        };

        assert_eq!(Sample::from(core::Sample::from(sample)), sample);
    }
}
