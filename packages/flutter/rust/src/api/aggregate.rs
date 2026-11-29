use flutter_rust_bridge::frb;

use super::readings::Sample;
pub use blerivo_ffi::aggregate::{MergeError, MergedSample, SourceSamples};

/// One source's samples, labelled however the app names it, such as a watch address or "health-connect".
#[frb(mirror(SourceSamples))]
pub struct _SourceSamples {
    pub source: String,
    pub samples: Vec<Sample>,
}

#[frb(mirror(MergedSample))]
pub struct _MergedSample {
    pub source: String,
    pub sample: Sample,
}

#[frb(mirror(MergeError))]
pub enum _MergeError {
    ReversedSample {
        source: String,
        start_unix_seconds: u32,
        end_unix_seconds: u32,
    },
}

/// Joins one person's samples into one timeline; earlier sources win where samples of one kind overlap.
pub fn merge(sources_by_priority: Vec<SourceSamples>) -> Result<Vec<MergedSample>, MergeError> {
    blerivo_ffi::aggregate::merge(sources_by_priority)
}
