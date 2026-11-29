use super::{Error, KeyFlag, request_frame};
use crate::time::{UnixSeconds, UtcOffset};

const DATA_COMMAND: u8 = 0x05;
const SECONDS_FROM_1970_TO_2000: i64 = 946_684_800;
const SECONDS_PER_MINUTE: i64 = 60;
const HEART_RATE_RECORD_LENGTH: usize = 6;
const ACTIVITY_RECORD_LENGTH: usize = 16;
const SLEEP_RECORD_LENGTH: usize = 7;

/// A stored history the watch keeps until the phone deletes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum History {
    Activity = 0x02,
    HeartRate = 0x03,
    Sleep = 0x05,
}

pub fn history_read_request(history: History) -> Vec<u8> {
    request_frame(DATA_COMMAND, history as u8, KeyFlag::Read, &[])
        .expect("an empty payload always fits a frame")
}

/// Sent after every non-empty batch so the watch releases those records.
pub fn history_delete_request(history: History) -> Vec<u8> {
    request_frame(DATA_COMMAND, history as u8, KeyFlag::Delete, &[])
        .expect("an empty payload always fits a frame")
}

/// Seconds since 2000-01-01T00:00:00 in the watch's local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeviceTime(pub u32);

impl DeviceTime {
    pub fn instant(&self, offset: UtcOffset) -> Option<UnixSeconds> {
        let local = i64::from(self.0) + SECONDS_FROM_1970_TO_2000;
        let utc = local - i64::from(offset.minutes) * SECONDS_PER_MINUTE;
        u32::try_from(utc).ok().map(UnixSeconds)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateRecord {
    pub at: DeviceTime,
    pub bpm: u8,
}

/// Steps are the running total for the day at `at`; consecutive records give the steps in between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityRecord {
    pub at: DeviceTime,
    pub daily_steps: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepMode {
    Deep,
    Light,
    Awake,
    Nap,
    Rem,
    Start,
    Other(u8),
}

impl From<u8> for SleepMode {
    fn from(code: u8) -> Self {
        match code {
            1 => SleepMode::Deep,
            2 => SleepMode::Light,
            3 => SleepMode::Awake,
            8 => SleepMode::Nap,
            9 => SleepMode::Rem,
            17 => SleepMode::Start,
            other => SleepMode::Other(other),
        }
    }
}

/// A mode that starts at `at` and lasts until the next point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepPoint {
    pub at: DeviceTime,
    pub mode: SleepMode,
}

pub fn decode_heart_rate_records(payload: &[u8]) -> Result<Vec<HeartRateRecord>, Error> {
    fixed_records::<HEART_RATE_RECORD_LENGTH, _>(payload, |record| HeartRateRecord {
        at: device_time(record),
        bpm: record[4],
    })
}

pub fn decode_activity_records(payload: &[u8]) -> Result<Vec<ActivityRecord>, Error> {
    fixed_records::<ACTIVITY_RECORD_LENGTH, _>(payload, |record| ActivityRecord {
        at: device_time(record),
        daily_steps: u32::from_be_bytes([0, record[5], record[6], record[7]]),
    })
}

pub fn decode_sleep_points(payload: &[u8]) -> Result<Vec<SleepPoint>, Error> {
    fixed_records::<SLEEP_RECORD_LENGTH, _>(payload, |record| SleepPoint {
        at: device_time(record),
        mode: SleepMode::from(record[4]),
    })
}

fn fixed_records<const LENGTH: usize, T>(
    payload: &[u8],
    decode: impl Fn(&[u8; LENGTH]) -> T,
) -> Result<Vec<T>, Error> {
    if !payload.len().is_multiple_of(LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: LENGTH,
        });
    }
    let (records, _) = payload.as_chunks::<LENGTH>();
    Ok(records.iter().map(decode).collect())
}

fn device_time(record: &[u8]) -> DeviceTime {
    DeviceTime(u32::from_be_bytes([
        record[0], record[1], record[2], record[3],
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_08_00_LOCAL: DeviceTime = DeviceTime(849_254_400);

    #[test]
    fn builds_the_documented_history_reads() {
        let reads: Vec<_> = [History::Activity, History::HeartRate, History::Sleep]
            .into_iter()
            .map(history_read_request)
            .collect();

        assert_eq!(
            reads,
            vec![
                vec![0xAB, 0x01, 0x00, 0x03, 0xAD, 0x10, 0x05, 0x02, 0x10],
                vec![0xAB, 0x01, 0x00, 0x03, 0x3D, 0x11, 0x05, 0x03, 0x10],
                vec![0xAB, 0x01, 0x00, 0x03, 0x9D, 0x12, 0x05, 0x05, 0x10],
            ]
        );
    }

    #[test]
    fn builds_the_documented_heart_rate_delete() {
        assert_eq!(
            history_delete_request(History::HeartRate),
            vec![0xAB, 0x01, 0x00, 0x03, 0xE5, 0x10, 0x05, 0x03, 0x30]
        );
    }

    #[test]
    fn converts_device_time_to_an_instant_with_the_offset() {
        assert_eq!(
            NOVEMBER_29_2026_08_00_LOCAL.instant(UtcOffset { minutes: 330 }),
            Some(UnixSeconds(1_795_919_400))
        );
    }

    #[test]
    fn decodes_heart_rate_records() {
        let payload = [
            0x32, 0x9E, 0x98, 0x00, 72, 0x00, 0x32, 0x9E, 0x99, 0x2C, 80, 0x00,
        ];

        assert_eq!(
            decode_heart_rate_records(&payload),
            Ok(vec![
                HeartRateRecord {
                    at: NOVEMBER_29_2026_08_00_LOCAL,
                    bpm: 72
                },
                HeartRateRecord {
                    at: DeviceTime(849_254_700),
                    bpm: 80
                },
            ])
        );
    }

    #[test]
    fn decodes_the_running_daily_step_total_as_u24_big_endian() {
        let payload = [
            0x32, 0x9E, 0x98, 0x00, 0x08, 0x01, 0x86, 0xA0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];

        assert_eq!(
            decode_activity_records(&payload),
            Ok(vec![ActivityRecord {
                at: NOVEMBER_29_2026_08_00_LOCAL,
                daily_steps: 100_000
            }])
        );
    }

    #[test]
    fn decodes_sleep_points_with_their_modes() {
        let payload = [0x32, 0x9E, 0x98, 0x00, 0x11, 0x00, 0x00];

        assert_eq!(
            decode_sleep_points(&payload),
            Ok(vec![SleepPoint {
                at: NOVEMBER_29_2026_08_00_LOCAL,
                mode: SleepMode::Start
            }])
        );
    }

    #[test]
    fn maps_every_documented_sleep_mode() {
        let modes: Vec<SleepMode> = [1, 2, 3, 8, 9, 17, 4]
            .into_iter()
            .map(SleepMode::from)
            .collect();

        assert_eq!(
            modes,
            vec![
                SleepMode::Deep,
                SleepMode::Light,
                SleepMode::Awake,
                SleepMode::Nap,
                SleepMode::Rem,
                SleepMode::Start,
                SleepMode::Other(4)
            ]
        );
    }

    #[test]
    fn rejects_a_payload_that_splits_a_record() {
        assert_eq!(
            decode_heart_rate_records(&[0; 7]),
            Err(Error::InvalidRecordLength {
                length: 7,
                record_length: 6
            })
        );
    }
}
