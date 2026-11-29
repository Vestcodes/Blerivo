//! Health readings shared by every protocol.

use crate::time::MinuteOfDay;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepStage {
    Awake,
    Light,
    Deep,
    Rem,
    Unknown(u8),
}

/// The 0 to 3 coding that Moyoung and ZH both use.
impl From<u8> for SleepStage {
    fn from(code: u8) -> Self {
        match code {
            0 => SleepStage::Awake,
            1 => SleepStage::Light,
            2 => SleepStage::Deep,
            3 => SleepStage::Rem,
            other => SleepStage::Unknown(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateSample {
    pub starts_at: MinuteOfDay,
    pub bpm: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepSample {
    pub starts_at: MinuteOfDay,
    pub steps: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_every_documented_stage_code() {
        let stages: Vec<SleepStage> = (0..=3).map(SleepStage::from).collect();

        assert_eq!(
            stages,
            vec![
                SleepStage::Awake,
                SleepStage::Light,
                SleepStage::Deep,
                SleepStage::Rem
            ]
        );
    }

    #[test]
    fn keeps_an_undocumented_stage_code() {
        assert_eq!(SleepStage::from(7), SleepStage::Unknown(7));
    }
}
