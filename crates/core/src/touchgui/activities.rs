use super::bytes::{byte_at, u16_at, u32_at};
use super::packets::{counted_bytes, packet, packets_from};
use super::workouts::{SpeedRange, ZoneTimes, speed_range};
use super::{Error, ShortFrame, encode_short_frame};
use crate::time::LocalDateTime;

const ACTIVITY_COMMAND: u8 = 0x09;
const COUNT_KEY: u8 = 0x07;
const DATA_KEY: u8 = 0x04;
const REQUEST_NEXT: u8 = 0x01;
const END_SERIAL: u8 = 0x00;

const TIME_SERIAL: u8 = 1;
const TOTALS_SERIAL: u8 = 2;
const HEART_RATE_SUMMARY_SERIAL: u8 = 3;
const FIRST_HEART_RATE_SERIAL: u8 = 4;

const COUNT_OFFSET: usize = 0;
const SERIAL_OFFSET: usize = 0;
const YEAR_OFFSET: usize = 2;
const MONTH_OFFSET: usize = 3;
const DAY_OFFSET: usize = 4;
const HOUR_OFFSET: usize = 5;
const MINUTE_OFFSET: usize = 6;
const SECOND_OFFSET: usize = 7;
const FIRST_YEAR: u16 = 2000;

const SPORT_TYPE_OFFSET: usize = 2;
const STEPS_OFFSET: usize = 3;
const DURATION_OFFSET: usize = 7;
const CALORIES_OFFSET: usize = 9;
const DISTANCE_OFFSET: usize = 11;

const AVERAGE_HEART_RATE_OFFSET: usize = 2;
const MAX_HEART_RATE_OFFSET: usize = 3;
const WARM_UP_TIME_OFFSET: usize = 4;
const FAT_BURN_TIME_OFFSET: usize = 5;
const AEROBIC_TIME_OFFSET: usize = 6;
const ANAEROBIC_TIME_OFFSET: usize = 7;
const EXTREME_TIME_OFFSET: usize = 8;
const CADENCE_OFFSET: usize = 9;
const STRIDE_OFFSET: usize = 11;
const SPEEDS_OFFSET: usize = 12;

/// An activity from the legacy sync of watches that are not V3. `sport_type` is the vendor's sport code; the vendor
/// states no unit for the raw values, and the heart rates come with no interval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    pub started_at: LocalDateTime,
    pub sport_type: u8,
    pub steps: u32,
    pub raw_duration: u16,
    pub raw_calories: u16,
    pub raw_distance: u32,
    pub average_bpm: u8,
    pub max_bpm: u8,
    pub zone_times: ZoneTimes,
    pub raw_cadence: u16,
    pub raw_stride: u8,
    pub speed: SpeedRange,
    pub heart_rates_bpm: Vec<u8>,
}

/// Starts the legacy activity sync.
pub fn activity_count_request() -> Vec<u8> {
    activity_frame(COUNT_KEY, &[])
}

pub fn decode_activity_count(payload: &[u8]) -> Result<u8, Error> {
    byte_at(payload, COUNT_OFFSET)
}

/// Reads the next activity; its packets end with an 09 04 frame whose serial is 0.
pub fn activity_request() -> Vec<u8> {
    activity_frame(DATA_KEY, &[REQUEST_NEXT])
}

/// Sent after each activity; the watch echoes it.
pub fn activity_acknowledgement() -> Vec<u8> {
    activity_frame(DATA_KEY, &[END_SERIAL])
}

pub fn ends_activity(frame: &ShortFrame) -> bool {
    frame.command == ACTIVITY_COMMAND
        && frame.key == DATA_KEY
        && frame.payload.get(SERIAL_OFFSET) == Some(&END_SERIAL)
}

fn activity_frame(key: u8, payload: &[u8]) -> Vec<u8> {
    encode_short_frame(ACTIVITY_COMMAND, key, payload).expect("an activity request fits a frame")
}

/// The payloads of one activity's 09 04 packets before the end frame.
pub fn decode_activity(packets: &[Vec<u8>]) -> Result<Activity, Error> {
    let time = packet(packets, TIME_SERIAL)?;
    let totals = packet(packets, TOTALS_SERIAL)?;
    let heart_rate = packet(packets, HEART_RATE_SUMMARY_SERIAL)?;
    let heart_rates_bpm = packets_from(packets, FIRST_HEART_RATE_SERIAL)
        .map(counted_bytes)
        .collect::<Result<Vec<_>, _>>()?
        .concat();
    Ok(Activity {
        started_at: started_at(time)?,
        sport_type: byte_at(totals, SPORT_TYPE_OFFSET)?,
        steps: u32_at(totals, STEPS_OFFSET)?,
        raw_duration: u16_at(totals, DURATION_OFFSET)?,
        raw_calories: u16_at(totals, CALORIES_OFFSET)?,
        raw_distance: u32_at(totals, DISTANCE_OFFSET)?,
        average_bpm: byte_at(heart_rate, AVERAGE_HEART_RATE_OFFSET)?,
        max_bpm: byte_at(heart_rate, MAX_HEART_RATE_OFFSET)?,
        zone_times: zone_times(heart_rate)?,
        raw_cadence: u16_at(heart_rate, CADENCE_OFFSET)?,
        raw_stride: byte_at(heart_rate, STRIDE_OFFSET)?,
        speed: speed_range(heart_rate, SPEEDS_OFFSET)?,
        heart_rates_bpm,
    })
}

/// The year is one byte counted from 2000.
fn started_at(packet: &[u8]) -> Result<LocalDateTime, Error> {
    Ok(LocalDateTime {
        year: FIRST_YEAR + u16::from(byte_at(packet, YEAR_OFFSET)?),
        month: byte_at(packet, MONTH_OFFSET)?,
        day: byte_at(packet, DAY_OFFSET)?,
        hour: byte_at(packet, HOUR_OFFSET)?,
        minute: byte_at(packet, MINUTE_OFFSET)?,
        second: byte_at(packet, SECOND_OFFSET)?,
    })
}

/// One byte per zone here, where the V3 summary has two.
fn zone_times(packet: &[u8]) -> Result<ZoneTimes, Error> {
    let zone = |offset| byte_at(packet, offset).map(u16::from);
    Ok(ZoneTimes {
        warm_up: zone(WARM_UP_TIME_OFFSET)?,
        fat_burn: zone(FAT_BURN_TIME_OFFSET)?,
        aerobic: zone(AEROBIC_TIME_OFFSET)?,
        anaerobic: zone(ANAEROBIC_TIME_OFFSET)?,
        extreme: zone(EXTREME_TIME_OFFSET)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIME: [u8; 18] = [
        0x01, 0x09, 0x1A, 0x0B, 0x1D, 0x07, 0x0F, 0x00, 0x37, 0x90, 0x01, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];
    const TOTALS: [u8; 18] = [
        0x02, 0x0D, 0x04, 0x80, 0x0C, 0x00, 0x00, 0x23, 0x00, 0xB4, 0x00, 0xC4, 0x09, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];
    const HEART_RATE_SUMMARY: [u8; 18] = [
        0x03, 0x10, 0x80, 0xA5, 0x02, 0x0A, 0x0F, 0x06, 0x01, 0x96, 0x00, 0x4B, 0x55, 0x00, 0x78,
        0x00, 0x1E, 0x00,
    ];
    const HEART_RATES_4: [u8; 18] = [
        0x04, 0x05, 0x78, 0x7D, 0x82, 0x87, 0x8C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];
    const HEART_RATES_5: [u8; 18] = [
        0x05, 0x02, 0x96, 0x91, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];

    fn packets() -> Vec<Vec<u8>> {
        [
            TIME,
            TOTALS,
            HEART_RATE_SUMMARY,
            HEART_RATES_4,
            HEART_RATES_5,
        ]
        .iter()
        .map(|packet| packet.to_vec())
        .collect()
    }

    #[test]
    fn builds_the_documented_activity_requests() {
        assert_eq!(
            [
                activity_count_request(),
                activity_request(),
                activity_acknowledgement()
            ],
            [
                vec![0x09, 0x07],
                vec![0x09, 0x04, 0x01],
                vec![0x09, 0x04, 0x00]
            ]
        );
    }

    #[test]
    fn reads_the_activity_count() {
        assert_eq!(decode_activity_count(&[0x02]), Ok(2));
    }

    #[test]
    fn recognises_the_activity_end_frame() {
        let ends = [(0x04, 0x00), (0x04, 0x01), (0x07, 0x00)].map(|(key, serial)| {
            ends_activity(&ShortFrame {
                command: 0x09,
                key,
                payload: vec![serial],
            })
        });

        assert_eq!(ends, [true, false, false]);
    }

    #[test]
    fn decodes_an_activity() {
        assert_eq!(
            decode_activity(&packets()),
            Ok(Activity {
                started_at: LocalDateTime {
                    year: 2026,
                    month: 11,
                    day: 29,
                    hour: 7,
                    minute: 15,
                    second: 0,
                },
                sport_type: 4,
                steps: 3200,
                raw_duration: 35,
                raw_calories: 180,
                raw_distance: 2500,
                average_bpm: 128,
                max_bpm: 165,
                zone_times: ZoneTimes {
                    warm_up: 2,
                    fat_burn: 10,
                    aerobic: 15,
                    anaerobic: 6,
                    extreme: 1,
                },
                raw_cadence: 150,
                raw_stride: 75,
                speed: SpeedRange {
                    raw_average: 85,
                    raw_max: 120,
                    raw_min: 30,
                },
                heart_rates_bpm: vec![120, 125, 130, 135, 140, 150, 145],
            })
        );
    }

    #[test]
    fn rejects_an_activity_without_its_heart_rate_summary() {
        let mut packets = packets();
        packets.remove(2);

        assert_eq!(
            decode_activity(&packets),
            Err(Error::MissingPacket { serial: 3 })
        );
    }
}
