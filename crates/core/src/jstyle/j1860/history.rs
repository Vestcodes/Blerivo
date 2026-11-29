use crate::jstyle::bcd::{encode_date, encode_date_time};
use crate::jstyle::{Error, encode_command};
use crate::time::LocalDateTime;

pub(super) const GPS_TRACK: u8 = 0x5A;
const START: u8 = 0x00;
const CONTINUE: u8 = 0x02;
const DELETE: u8 = 0x99;
const RESERVED: [u8; 2] = [0x00; 2];

/// History types requested with the phone's clock; GPS tracks have commands of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum History {
    Steps = 0x52,
    Sleep = 0x53,
    MinuteHeartRate = 0x54,
    SpotHeartRate = 0x55,
    Vitals = 0x56,
    Workouts = 0x5C,
    Spo2 = 0x60,
}

/// The first request of a read, with the phone's local time (its date only for SpO2).
pub fn history_start_command(history: History, now: LocalDateTime) -> Result<Vec<u8>, Error> {
    history_command(history, START, now)
}

/// The next batch of a read; the vendor app sends it after 50 notifications without an end marker.
pub fn history_continue_command(history: History, now: LocalDateTime) -> Result<Vec<u8>, Error> {
    history_command(history, CONTINUE, now)
}

/// Records stay on the watch after a read until deleted; no delete is documented for SpO2.
pub fn history_delete_command(history: History, now: LocalDateTime) -> Result<Vec<u8>, Error> {
    if history == History::Spo2 {
        return Err(Error::DeleteNotDocumented {
            command: History::Spo2 as u8,
        });
    }
    history_command(history, DELETE, now)
}

fn history_command(history: History, mode: u8, now: LocalDateTime) -> Result<Vec<u8>, Error> {
    let mut payload = vec![mode];
    payload.extend_from_slice(&RESERVED);
    payload.extend_from_slice(&phone_clock(history, now)?);
    encode_command(history as u8, &payload)
}

fn phone_clock(history: History, now: LocalDateTime) -> Result<Vec<u8>, Error> {
    match history {
        History::Spo2 => Ok(encode_date(now.date())?.to_vec()),
        _ => Ok(encode_date_time(now)?.to_vec()),
    }
}

pub fn gps_track_start_command() -> Vec<u8> {
    gps_track_command(START)
}

pub fn gps_track_continue_command() -> Vec<u8> {
    gps_track_command(CONTINUE)
}

pub fn gps_track_delete_command() -> Vec<u8> {
    gps_track_command(DELETE)
}

fn gps_track_command(mode: u8) -> Vec<u8> {
    encode_command(GPS_TRACK, &[mode]).expect("one byte always fits a frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODE_INDEX: usize = 1;
    const NOVEMBER_29_2026_19_30_05: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 19,
        minute: 30,
        second: 5,
    };

    #[test]
    fn starts_a_steps_read_with_the_phone_clock() {
        assert_eq!(
            history_start_command(History::Steps, NOVEMBER_29_2026_19_30_05),
            Ok(vec![
                0x52, 0x00, 0x00, 0x00, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00
            ])
        );
    }

    #[test]
    fn continues_a_read_with_mode_02() {
        assert_eq!(
            history_continue_command(History::Sleep, NOVEMBER_29_2026_19_30_05)
                .map(|frame| frame[MODE_INDEX]),
            Ok(0x02)
        );
    }

    #[test]
    fn deletes_workouts_with_mode_99() {
        assert_eq!(
            history_delete_command(History::Workouts, NOVEMBER_29_2026_19_30_05),
            Ok(vec![
                0x5C, 0x99, 0x00, 0x00, 0x26, 0x11, 0x29, 0x19, 0x30, 0x05, 0x00, 0x00, 0x00, 0x00,
                0x00, 0xA3
            ])
        );
    }

    #[test]
    fn starts_an_spo2_read_with_the_date_only() {
        assert_eq!(
            history_start_command(History::Spo2, NOVEMBER_29_2026_19_30_05),
            Ok(vec![
                0x60, 0x00, 0x00, 0x00, 0x26, 0x11, 0x29, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0xC0
            ])
        );
    }

    #[test]
    fn rejects_an_spo2_delete() {
        assert_eq!(
            history_delete_command(History::Spo2, NOVEMBER_29_2026_19_30_05),
            Err(Error::DeleteNotDocumented { command: 0x60 })
        );
    }

    #[test]
    fn sends_each_history_type_as_its_command() {
        let commands: Vec<u8> = [
            History::Steps,
            History::Sleep,
            History::MinuteHeartRate,
            History::SpotHeartRate,
            History::Vitals,
            History::Workouts,
            History::Spo2,
        ]
        .into_iter()
        .map(|history| history_start_command(history, NOVEMBER_29_2026_19_30_05).unwrap()[0])
        .collect();

        assert_eq!(commands, vec![0x52, 0x53, 0x54, 0x55, 0x56, 0x5C, 0x60]);
    }

    #[test]
    fn starts_a_gps_track_read_without_a_date() {
        assert_eq!(
            gps_track_start_command(),
            vec![
                0x5A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x5A
            ]
        );
    }

    #[test]
    fn continues_a_gps_track_read_with_mode_02() {
        assert_eq!(gps_track_continue_command()[MODE_INDEX], 0x02);
    }

    #[test]
    fn deletes_gps_tracks_with_mode_99() {
        assert_eq!(
            gps_track_delete_command(),
            vec![
                0x5A, 0x99, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0xF3
            ]
        );
    }
}
