use flutter_rust_bridge::frb;

pub use blerivo_ffi::readings::{Measurement, Sample, SleepStage};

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
    /// Active energy burned over the sample's interval, in kilocalories.
    ActiveEnergy {
        kilocalories: u32,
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
