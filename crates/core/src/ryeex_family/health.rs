use crate::readings::SleepStage;
use crate::time::UnixSeconds;

/// Per-interval amounts: item `i` covers `i × interval` seconds from the record's local midnight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Series {
    pub interval_seconds: u32,
    pub total: u32,
    pub items: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub interval_seconds: u32,
    pub max: u32,
    pub min: u32,
    pub avg: u32,
}

/// `kind` is the item's type field: 1 is automatic on Ryeex, and Noise_Wear leaves it open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub offset_seconds: u32,
    pub value: u32,
    pub kind: u32,
}

/// Readings whose offsets count seconds from the record's local midnight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readings {
    pub summary: Summary,
    pub items: Vec<Reading>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRate {
    pub readings: Readings,
    pub resting_bpm: u32,
    pub resting_offset_seconds: u32,
}

/// Stress has no unit in the facts; the vendor apps ignore the level ratios.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stress {
    pub readings: Readings,
    pub level_ratios: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepDurations {
    pub total_seconds: u32,
    pub deep_seconds: u32,
    pub light_seconds: u32,
    pub awake_seconds: u32,
    pub rem_seconds: u32,
}

/// Segments follow each other from `start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSegment {
    pub duration_seconds: u32,
    pub stage: SleepStage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sleep {
    pub start: UnixSeconds,
    pub end: UnixSeconds,
    pub durations: SleepDurations,
    pub segments: Vec<SleepSegment>,
}

/// Raw values: the facts give neither the scale nor whether skin or body temperature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Temperature {
    pub summary: Summary,
    pub items: Vec<u32>,
}
