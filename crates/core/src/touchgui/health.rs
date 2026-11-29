use super::bytes::{byte_at, u16_at, u32_at};
use super::{Error, ShortFrame, encode_short_frame};

const HEALTH_SYNC_COMMAND: u8 = 0x08;
const SYNC_START_KEY: u8 = 0x01;
const SYNC_END_KEY: u8 = 0x02;
const DAY_END_KEY: u8 = 0xEE;
const REQUEST_DAY: u8 = 0x01;
const ACKNOWLEDGE_DAY: u8 = 0x02;
const GET_COMMAND: u8 = 0x02;
const SYNC_COUNTS_KEY: u8 = 0xF3;

const STEP_DAYS_OFFSET: usize = 2;
const SLEEP_DAYS_OFFSET: usize = 3;
const HEART_RATE_DAYS_OFFSET: usize = 4;
const BLOOD_PRESSURE_DAYS_OFFSET: usize = 5;

const TOTAL_SIZE_OFFSET: usize = 0;
const ACTIVITY_COUNT_OFFSET: usize = 4;
const GPS_COUNT_OFFSET: usize = 6;
const SPO2_COUNT_OFFSET: usize = 8;
const SWIM_COUNT_OFFSET: usize = 10;
const STRESS_COUNT_OFFSET: usize = 12;
const HEART_RATE_COUNT_OFFSET: usize = 14;
const BREATH_TRAINING_COUNT_OFFSET: usize = 16;

/// The day a 08 xx request asks for, by its key: today or one history day, repeated for each stored day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthDay {
    TodaySteps = 0x03,
    TodaySleep = 0x04,
    HistorySteps = 0x05,
    HistorySleep = 0x06,
    TodayHeartRate = 0x07,
    HistoryHeartRate = 0x08,
}

/// History days stored per type; no command reads blood pressure days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthDayCounts {
    pub step_days: u8,
    pub sleep_days: u8,
    pub heart_rate_days: u8,
    pub blood_pressure_days: u8,
}

/// Counts of the long frame data sets; SpO2 is synced only when `spo2` is above 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncCounts {
    pub total_size: u32,
    pub activities: u16,
    pub gps: u16,
    pub spo2: u16,
    pub swims: u16,
    pub stress: u16,
    pub heart_rate: u16,
    pub breath_training: Option<u16>,
}

/// Starts a health sync; the reply holds the stored history days.
pub fn health_sync_start_request() -> Vec<u8> {
    health_request(SYNC_START_KEY, &[])
}

pub fn decode_health_day_counts(payload: &[u8]) -> Result<HealthDayCounts, Error> {
    Ok(HealthDayCounts {
        step_days: byte_at(payload, STEP_DAYS_OFFSET)?,
        sleep_days: byte_at(payload, SLEEP_DAYS_OFFSET)?,
        heart_rate_days: byte_at(payload, HEART_RATE_DAYS_OFFSET)?,
        blood_pressure_days: byte_at(payload, BLOOD_PRESSURE_DAYS_OFFSET)?,
    })
}

/// Sent once every requested day has been read.
pub fn health_sync_end_request() -> Vec<u8> {
    health_request(SYNC_END_KEY, &[])
}

/// The watch answers with numbered packets on the same command and key, then an 08 EE frame.
pub fn health_day_request(day: HealthDay) -> Vec<u8> {
    health_request(day as u8, &[REQUEST_DAY])
}

/// Sent after the 08 EE frame; wait for its echo before the next request.
pub fn health_day_acknowledgement(day: HealthDay) -> Vec<u8> {
    health_request(day as u8, &[ACKNOWLEDGE_DAY])
}

pub fn ends_health_day(frame: &ShortFrame) -> bool {
    frame.command == HEALTH_SYNC_COMMAND && frame.key == DAY_END_KEY
}

/// Sent after the health sync start when SpO2 or stress is wanted.
pub fn sync_counts_request() -> Vec<u8> {
    encode_short_frame(GET_COMMAND, SYNC_COUNTS_KEY, &[]).expect("an empty payload fits a frame")
}

/// The breath training count is present only when the reply is long enough.
pub fn decode_sync_counts(payload: &[u8]) -> Result<SyncCounts, Error> {
    Ok(SyncCounts {
        total_size: u32_at(payload, TOTAL_SIZE_OFFSET)?,
        activities: u16_at(payload, ACTIVITY_COUNT_OFFSET)?,
        gps: u16_at(payload, GPS_COUNT_OFFSET)?,
        spo2: u16_at(payload, SPO2_COUNT_OFFSET)?,
        swims: u16_at(payload, SWIM_COUNT_OFFSET)?,
        stress: u16_at(payload, STRESS_COUNT_OFFSET)?,
        heart_rate: u16_at(payload, HEART_RATE_COUNT_OFFSET)?,
        breath_training: u16_at(payload, BREATH_TRAINING_COUNT_OFFSET).ok(),
    })
}

fn health_request(key: u8, payload: &[u8]) -> Vec<u8> {
    encode_short_frame(HEALTH_SYNC_COMMAND, key, payload).expect("a health request fits a frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNC_COUNTS: [u8; 18] = [
        0x00, 0x10, 0x00, 0x00, 0x02, 0x00, 0x01, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x05,
        0x00, 0x01, 0x00,
    ];
    const DAYS: [HealthDay; 6] = [
        HealthDay::TodaySteps,
        HealthDay::TodaySleep,
        HealthDay::HistorySteps,
        HealthDay::HistorySleep,
        HealthDay::TodayHeartRate,
        HealthDay::HistoryHeartRate,
    ];

    #[test]
    fn builds_the_documented_start_end_and_counts_requests() {
        assert_eq!(
            [
                health_sync_start_request(),
                health_sync_end_request(),
                sync_counts_request()
            ],
            [vec![0x08, 0x01], vec![0x08, 0x02], vec![0x02, 0xF3]]
        );
    }

    #[test]
    fn requests_each_day_with_its_documented_key() {
        let requests: Vec<Vec<u8>> = DAYS.into_iter().map(health_day_request).collect();

        assert_eq!(
            requests,
            vec![
                vec![0x08, 0x03, 0x01],
                vec![0x08, 0x04, 0x01],
                vec![0x08, 0x05, 0x01],
                vec![0x08, 0x06, 0x01],
                vec![0x08, 0x07, 0x01],
                vec![0x08, 0x08, 0x01],
            ]
        );
    }

    #[test]
    fn acknowledges_a_day_with_02() {
        assert_eq!(
            health_day_acknowledgement(HealthDay::TodayHeartRate),
            vec![0x08, 0x07, 0x02]
        );
    }

    #[test]
    fn recognises_the_day_end_frame() {
        let frames = [(0x08, 0xEE), (0x08, 0x03), (0x09, 0xEE)].map(|(command, key)| {
            ends_health_day(&ShortFrame {
                command,
                key,
                payload: vec![],
            })
        });

        assert_eq!(frames, [true, false, false]);
    }

    #[test]
    fn decodes_the_history_day_counts() {
        assert_eq!(
            decode_health_day_counts(&[0x01, 0x00, 0x07, 0x06, 0x07, 0x00]),
            Ok(HealthDayCounts {
                step_days: 7,
                sleep_days: 6,
                heart_rate_days: 7,
                blood_pressure_days: 0,
            })
        );
    }

    #[test]
    fn decodes_the_sync_counts() {
        assert_eq!(
            decode_sync_counts(&SYNC_COUNTS),
            Ok(SyncCounts {
                total_size: 4096,
                activities: 2,
                gps: 1,
                spo2: 3,
                swims: 0,
                stress: 4,
                heart_rate: 5,
                breath_training: Some(1),
            })
        );
    }

    #[test]
    fn leaves_out_the_breath_training_count_of_a_short_reply() {
        assert_eq!(
            decode_sync_counts(&SYNC_COUNTS[..16]).map(|counts| counts.breath_training),
            Ok(None)
        );
    }
}
