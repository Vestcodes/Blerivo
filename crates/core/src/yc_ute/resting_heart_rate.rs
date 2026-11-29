use super::frame::date_at;
use crate::readings::{Measurement, Sample};
use crate::time::{LocalDateTime, UtcOffset};

const RESTING_HEART_RATE_PUSH: [u8; 2] = [0xF7, 0x05];
const DATE_OFFSET: usize = 2;
const HOUR_OFFSET: usize = 6;
const MINUTE_OFFSET: usize = 7;
const BPM_OFFSET: usize = 8;
const PUSH_LENGTH: usize = 9;
const NO_RATE: u8 = 0;

/// The watch's unsolicited f7 05 resting rate, at the minute it stamps; a push that cannot be read is no reading.
pub(super) fn resting_heart_rate_push(frame: &[u8], offset: UtcOffset) -> Option<Sample> {
    if !frame.starts_with(&RESTING_HEART_RATE_PUSH) || frame.len() < PUSH_LENGTH {
        return None;
    }
    let bpm = frame[BPM_OFFSET];
    if bpm == NO_RATE {
        return None;
    }
    let date = date_at(frame, DATE_OFFSET);
    let at = LocalDateTime {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: frame[HOUR_OFFSET],
        minute: frame[MINUTE_OFFSET],
        second: 0,
    }
    .instant(offset)?;
    Some(Sample {
        start: at,
        end: at,
        measurement: Measurement::RestingHeartRate { bpm },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const PUSH: [u8; 9] = [0xF7, 0x05, 0x07, 0xEA, 0x0B, 0x1D, 0x07, 0x1E, 0x3A];

    #[test]
    fn reads_the_rate_at_the_minute_the_watch_stamps() {
        assert_eq!(
            resting_heart_rate_push(&PUSH, INDIA),
            Some(Sample {
                start: UnixSeconds(1_795_917_600),
                end: UnixSeconds(1_795_917_600),
                measurement: Measurement::RestingHeartRate { bpm: 58 },
            })
        );
    }

    #[test]
    fn ignores_a_push_too_short_to_hold_the_rate() {
        assert_eq!(resting_heart_rate_push(&PUSH[..8], INDIA), None);
    }

    #[test]
    fn ignores_the_other_f7_frames() {
        let live_heart_rate = [0xF7, 0x03, 0x07, 0xEA, 0x0B, 0x1D, 0x07, 0x1E, 0x3A];

        assert_eq!(resting_heart_rate_push(&live_heart_rate, INDIA), None);
    }

    #[test]
    fn ignores_a_rate_of_zero() {
        let mut push = PUSH;
        push[BPM_OFFSET] = 0;

        assert_eq!(resting_heart_rate_push(&push, INDIA), None);
    }
}
