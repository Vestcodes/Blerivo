use super::{Error, encode_frame};
use crate::time::UtcOffset;

const SET_TIME_COMMAND: u8 = 0x31;
const SETTINGS_GROUP_COMMAND: u8 = 0xBB;
const TIME_ZONE_SETTING: [u8; 2] = [0x07, 0x00];
const WATCH_ZONE_HOURS: u8 = 8;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_MINUTE: i32 = 60;

/// The local wall-clock time, counted in seconds as if it were UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WallClockSeconds(pub i64);

/// The watch keeps local time in a GMT+8 frame, so the wall clock is shifted by eight hours.
pub fn set_time_command(wall_clock: WallClockSeconds) -> Result<Vec<u8>, Error> {
    let watch_seconds = wall_clock.0 - i64::from(WATCH_ZONE_HOURS) * SECONDS_PER_HOUR;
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
}
