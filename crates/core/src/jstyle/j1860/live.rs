use crate::jstyle::{Error, encode_command, reply_values};

pub(super) const REALTIME_DATA: u8 = 0x09;
const START: u8 = 1;
const WITH_HEART_RATE: u8 = 1;
const HEART_RATE_OFFSET: usize = 20;
const REALTIME_VALUES_LENGTH: usize = 22;

/// Starts the realtime pushes; the watch measures heart rate only with the flag set.
pub(super) fn start_heart_rate_command() -> Vec<u8> {
    encode_command(REALTIME_DATA, &[START, WITH_HEART_RATE]).expect("two bytes always fit a frame")
}

pub(super) fn stop_realtime_command() -> Vec<u8> {
    encode_command(REALTIME_DATA, &[]).expect("an empty payload always fits a frame")
}

/// The heart rate of a realtime push in bpm; 0 means the watch has none.
pub(super) fn decode_realtime_heart_rate(notification: &[u8]) -> Result<u8, Error> {
    let values = reply_values::<REALTIME_VALUES_LENGTH>(notification, REALTIME_DATA)?;
    Ok(values[HEART_RATE_OFFSET])
}
