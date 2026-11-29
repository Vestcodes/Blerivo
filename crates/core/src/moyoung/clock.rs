use super::{Error, encode_frame};
use crate::time::{UnixSeconds, UtcOffset};

const SET_TIME_COMMAND: u8 = 0x31;
const SETTINGS_GROUP_COMMAND: u8 = 0xBB;
const TIME_ZONE_SETTING: [u8; 2] = [0x07, 0x00];
const WATCH_ZONE_HOURS: u8 = 8;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_MINUTE: i32 = 60;
const WATCH_ZONE_SECONDS: i64 = WATCH_ZONE_HOURS as i64 * SECONDS_PER_HOUR;

/// The local wall-clock time, counted in seconds as if it were UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WallClockSeconds(pub i64);

/// A timestamp from the watch: local wall time counted as GMT+8 epoch seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WatchSeconds(pub u32);

impl WatchSeconds {
    /// The instant this names where local time is `offset` from UTC.
    pub fn instant(self, offset: UtcOffset) -> Option<UnixSeconds> {
        let wall_clock = i64::from(self.0) + WATCH_ZONE_SECONDS;
        let utc = wall_clock - i64::from(offset.minutes) * i64::from(SECONDS_PER_MINUTE);
        u32::try_from(utc).ok().map(UnixSeconds)
    }
}

/// The watch keeps local time in a GMT+8 frame, so the wall clock is shifted by eight hours.
pub fn set_time_command(wall_clock: WallClockSeconds) -> Result<Vec<u8>, Error> {
    let watch_seconds = wall_clock.0 - WATCH_ZONE_SECONDS;
    let seconds = u32::try_from(watch_seconds).map_err(|_| Error::ClockOutOfRange)?;
    let mut payload = seconds.to_be_bytes().to_vec();
    payload.push(WATCH_ZONE_HOURS);
    encode_frame(SET_TIME_COMMAND, &payload)
}

/// Sent right after the clock; the vendor app sends the standard offset, without daylight saving.
pub fn set_time_zone_command(standard_offset: UtcOffset) -> Vec<u8> {
    let seconds = i32::from(standard_offset.minutes) * SECONDS_PER_MINUTE;
    let mut payload = TIME_ZONE_SETTING.to_vec();
    payload.extend_from_slice(&seconds.to_le_bytes());
    encode_frame(SETTINGS_GROUP_COMMAND, &payload).expect("a time-zone payload always fits a frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_10_AM: WallClockSeconds = WallClockSeconds(1_795_946_400);

    #[test]
    fn sends_the_wall_clock_shifted_to_gmt_plus_8_in_big_endian() {
        let command = set_time_command(NOVEMBER_29_2026_10_AM);

        assert_eq!(
            command,
            Ok(vec![
                0xFE, 0xEA, 0x10, 0x0A, 0x31, 0x6B, 0x0B, 0x87, 0x20, 0x08
            ])
        );
    }

    #[test]
    fn rejects_a_wall_clock_before_the_watch_epoch() {
        assert_eq!(
            set_time_command(WallClockSeconds(0)),
            Err(Error::ClockOutOfRange)
        );
    }

    #[test]
    fn sends_the_offset_in_seconds_little_endian() {
        assert_eq!(
            set_time_zone_command(UtcOffset { minutes: 330 }),
            vec![
                0xFE, 0xEA, 0x10, 0x0B, 0xBB, 0x07, 0x00, 0x58, 0x4D, 0x00, 0x00
            ]
        );
    }

    #[test]
    fn sends_a_negative_offset_in_twos_complement() {
        let command = set_time_zone_command(UtcOffset { minutes: -210 });

        assert_eq!(command[7..], [0xC8, 0xCE, 0xFF, 0xFF]);
    }

    #[test]
    fn reads_a_watch_timestamp_as_local_time_at_the_offset() {
        let eight_am_in_india = WatchSeconds(1_795_910_400).instant(UtcOffset { minutes: 330 });

        assert_eq!(eight_am_in_india, Some(UnixSeconds(1_795_919_400)));
    }

    #[test]
    fn has_no_instant_before_1970() {
        let watch_epoch_ten_hours_east = WatchSeconds(0).instant(UtcOffset { minutes: 600 });

        assert_eq!(watch_epoch_ten_hours_east, None);
    }
}
