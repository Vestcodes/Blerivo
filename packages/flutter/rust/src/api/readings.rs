use flutter_rust_bridge::frb;

pub use blerivo_ffi::readings::{EcgRecording, Measurement, MicrovoltsPerUnit, Sample, SleepStage};

#[frb(mirror(SleepStage))]
pub enum _SleepStage {
    Awake,
    Light,
    Deep,
    Rem,
    Unknown { code: u8 },
}

#[frb(mirror(Measurement))]
pub enum _Measurement {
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
#[frb(mirror(Sample))]
pub struct _Sample {
    pub start_unix_seconds: u32,
    pub end_unix_seconds: u32,
    pub measurement: Measurement,
}

/// An ECG scale as an exact ratio: `microvolts` per `units` raw units.
#[frb(mirror(MicrovoltsPerUnit))]
pub struct _MicrovoltsPerUnit {
    pub microvolts: u32,
    pub units: u32,
}

/// One single-channel ECG recording; sample `i` was taken `i / sample_rate_hz` seconds after the start.
#[frb(mirror(EcgRecording))]
pub struct _EcgRecording {
    pub start_unix_seconds: u32,
    pub sample_rate_hz: u16,
    /// The watch's own units, kept as they arrived.
    pub raw_samples: Vec<i32>,
    /// Absent while the watch's scale is not settled.
    pub microvolts_per_unit: Option<MicrovoltsPerUnit>,
}
