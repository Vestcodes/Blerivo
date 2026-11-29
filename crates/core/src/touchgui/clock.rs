use crate::time::{UnixSeconds, UtcOffset};

const SECONDS_PER_MINUTE: i64 = 60;

/// Seconds since 1970 of the watch's local wall-clock time, counted as if it were UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WatchTime(pub u32);

impl WatchTime {
    /// The watch keeps no zone, so `offset` is the one in force at that time.
    pub fn instant(&self, offset: UtcOffset) -> Option<UnixSeconds> {
        let utc = i64::from(self.0) - i64::from(offset.minutes) * SECONDS_PER_MINUTE;
        u32::try_from(utc).ok().map(UnixSeconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_a_wall_clock_time_back_by_a_positive_offset() {
        let india = UtcOffset { minutes: 330 };

        assert_eq!(
            WatchTime(1_795_917_600).instant(india),
            Some(UnixSeconds(1_795_897_800))
        );
    }

    #[test]
    fn has_no_instant_before_1970() {
        let india = UtcOffset { minutes: 330 };

        assert_eq!(WatchTime(0).instant(india), None);
    }
}
