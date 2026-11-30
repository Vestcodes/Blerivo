use super::fields::{require_length, u16_le};
use super::{Error, encode_frame};

const SINGLE_HEART_RATE_COMMAND: u8 = 0x6D;
pub(super) const DYNAMIC_HEART_RATE_COMMAND: u8 = 0x68;
const START: u8 = 0x00;
const STOP: u8 = 0xFF;
const WORKOUT_UPDATE: u8 = 0x01;
const MEASUREMENT_LENGTH: usize = 2;
const MEASUREMENT_WITH_RR_LENGTH: usize = 4;
const RATE_INDEX: usize = 1;
const RR_INTERVAL_OFFSET: usize = 2;
const NO_RR_INTERVAL: u16 = 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateReading {
    pub bpm: u8,
}

/// A 0x68 reply while dynamic heart rate or a workout runs; the state codes are not named in the facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynamicHeartRateReply {
    HeartRate { bpm: u8 },
    WorkoutState(u8),
    State(u8),
}

/// A 2A37 notification as the vendor SDK reads it; the RR interval stays raw, as its unit is not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveHeartRate {
    pub bpm: u8,
    pub rr_interval: Option<u16>,
}

/// Live values meanwhile arrive on 2A37; the result comes back on 0x6D.
pub fn single_heart_rate_start() -> Vec<u8> {
    one_byte_command(SINGLE_HEART_RATE_COMMAND, START)
}

pub fn single_heart_rate_stop() -> Vec<u8> {
    one_byte_command(SINGLE_HEART_RATE_COMMAND, STOP)
}

pub fn dynamic_heart_rate_start() -> Vec<u8> {
    one_byte_command(DYNAMIC_HEART_RATE_COMMAND, START)
}

pub fn dynamic_heart_rate_stop() -> Vec<u8> {
    one_byte_command(DYNAMIC_HEART_RATE_COMMAND, STOP)
}

fn one_byte_command(command: u8, action: u8) -> Vec<u8> {
    encode_frame(command, &[action]).expect("a one-byte payload always fits a frame")
}

pub fn decode_single_heart_rate(payload: &[u8]) -> Result<HeartRateReading, Error> {
    let &bpm = payload.first().ok_or(Error::EmptyPayload)?;
    Ok(HeartRateReading { bpm })
}

/// Two bytes ending in 01 update a workout (FF = start failed); one byte is a state code; else byte 0 is the rate.
pub fn decode_dynamic_heart_rate(payload: &[u8]) -> Result<DynamicHeartRateReply, Error> {
    match *payload {
        [] => Err(Error::EmptyPayload),
        [state] => Ok(DynamicHeartRateReply::State(state)),
        [state, WORKOUT_UPDATE] => Ok(DynamicHeartRateReply::WorkoutState(state)),
        [bpm, ..] => Ok(DynamicHeartRateReply::HeartRate { bpm }),
    }
}

/// The flags byte is ignored, as the vendor SDK does; a 4-byte value carries an RR interval unless it is 1024.
pub fn decode_heart_rate_measurement(value: &[u8]) -> Result<LiveHeartRate, Error> {
    require_length(value, MEASUREMENT_LENGTH)?;
    let rr_interval = (value.len() == MEASUREMENT_WITH_RR_LENGTH)
        .then(|| u16_le(value, RR_INTERVAL_OFFSET))
        .filter(|interval| *interval != NO_RR_INTERVAL);
    Ok(LiveHeartRate {
        bpm: value[RATE_INDEX],
        rr_interval,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_documented_single_heart_rate_start() {
        assert_eq!(
            single_heart_rate_start(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x6D, 0x00]
        );
    }

    #[test]
    fn stops_a_single_heart_rate_with_ff() {
        assert_eq!(
            single_heart_rate_stop(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x6D, 0xFF]
        );
    }

    #[test]
    fn builds_the_documented_dynamic_heart_rate_start() {
        assert_eq!(
            dynamic_heart_rate_start(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x68, 0x00]
        );
    }

    #[test]
    fn stops_dynamic_heart_rate_with_ff() {
        assert_eq!(
            dynamic_heart_rate_stop(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x68, 0xFF]
        );
    }

    #[test]
    fn reads_the_single_result_from_the_first_byte() {
        assert_eq!(
            decode_single_heart_rate(&[74]),
            Ok(HeartRateReading { bpm: 74 })
        );
    }

    #[test]
    fn rejects_an_empty_single_result() {
        assert_eq!(decode_single_heart_rate(&[]), Err(Error::EmptyPayload));
    }

    #[test]
    fn reads_a_two_byte_reply_ending_in_01_as_a_workout_update() {
        assert_eq!(
            decode_dynamic_heart_rate(&[0xFF, 0x01]),
            Ok(DynamicHeartRateReply::WorkoutState(0xFF))
        );
    }

    #[test]
    fn reads_one_byte_as_a_state_code() {
        assert_eq!(
            decode_dynamic_heart_rate(&[0x02]),
            Ok(DynamicHeartRateReply::State(2))
        );
    }

    #[test]
    fn reads_any_other_longer_reply_as_a_live_rate() {
        assert_eq!(
            decode_dynamic_heart_rate(&[88, 0x00]),
            Ok(DynamicHeartRateReply::HeartRate { bpm: 88 })
        );
    }

    #[test]
    fn rejects_an_empty_dynamic_reply() {
        assert_eq!(decode_dynamic_heart_rate(&[]), Err(Error::EmptyPayload));
    }

    #[test]
    fn reads_the_rate_from_byte_1_and_the_rr_interval_after_it() {
        assert_eq!(
            decode_heart_rate_measurement(&[0x10, 72, 0x40, 0x03]),
            Ok(LiveHeartRate {
                bpm: 72,
                rr_interval: Some(832)
            })
        );
    }

    #[test]
    fn reads_rr_1024_as_no_interval() {
        let measurement = decode_heart_rate_measurement(&[0x10, 72, 0x00, 0x04]);

        assert_eq!(measurement.map(|live| live.rr_interval), Ok(None));
    }

    #[test]
    fn reads_a_two_byte_value_as_a_plain_rate() {
        assert_eq!(
            decode_heart_rate_measurement(&[0x00, 72]),
            Ok(LiveHeartRate {
                bpm: 72,
                rr_interval: None
            })
        );
    }

    #[test]
    fn rejects_a_value_without_the_rate_byte() {
        assert_eq!(
            decode_heart_rate_measurement(&[0x00]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 2
            })
        );
    }
}
