use super::{Error, encode_frame};

const SET_TIME_COMMAND: u8 = 0x31;
const WATCH_ZONE_HOURS: u8 = 8;
const SECONDS_PER_HOUR: i64 = 3_600;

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
}
