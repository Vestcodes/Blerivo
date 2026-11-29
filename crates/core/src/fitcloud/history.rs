use super::records::{MEASURED_RECORD_LENGTH, MeasuredValue, measured_value};
use super::{Error, Packet, encode_packet};

const SETTINGS_COMMAND: u8 = 0x02;
const DATA_COMMAND: u8 = 0x05;
const SYNC_KEY: u8 = 0x01;
const SYNC_SIZE_KEY: u8 = 0x05;
const SYNC_SIZE_REPLY_KEY: u8 = 0x06;
const SYNC_START_KEY: u8 = 0x07;
const SYNC_END_KEY: u8 = 0x08;
const SYNC_RESULT_KEY: u8 = 0x20;
const TODAY_TOTALS_KEY: u8 = 0x21;
const TODAY_TOTALS_REPLY_KEY: u8 = 0x22;
const SYNC_DATA_KEY: u8 = 0x30;
const SYNC_CHECK_KEY: u8 = 0x37;
const SYNC_CHECK_REPLY_KEY: u8 = 0x38;
const EXIT_SLEEP_KEY: u8 = 0x39;
const HEART_RATE_LIST_KEY: u8 = 0xE1;
const HEART_RATE_LIST_REPLY_KEY: u8 = 0xE2;
const LENGTH_MATCHED: u8 = 0x00;
const LENGTH_MISMATCHED: u8 = 0x01;
const SYNC_ALLOWED: u8 = 0x00;
const SYNC_CHECK_LENGTH: usize = 4;
const U32_LENGTH: usize = 4;
const TODAY_TOTALS_LENGTH: usize = 30;
const STEPS_OFFSET: usize = 0;
const DISTANCE_OFFSET: usize = 4;
const CALORIES_OFFSET: usize = 8;
const ACTIVE_MINUTES_OFFSET: usize = 30;

/// A history the watch streams after 05/01, decoded by the matching `decode_*_history`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncType {
    Steps = 1,
    Sleep = 2,
    HeartRate = 3,
    Spo2 = 4,
    BloodPressure = 5,
    Respiration = 6,
    /// Read by `decode_ecg_history`; the watch streams it raw, without 05/30 framing.
    Ecg = 7,
    Temperature = 17,
    Stress = 18,
    MeasuredHeartRate = 131,
    MeasuredSpo2 = 132,
    MeasuredBloodPressure = 133,
    MeasuredTemperature = 145,
}

/// The vendor app sends it before a sync in the foreground between 04:00 and 12:00; no reply comes.
pub fn exit_sleep_request() -> Vec<u8> {
    encode_packet(SETTINGS_COMMAND, EXIT_SLEEP_KEY, &[])
        .expect("an empty value always fits a packet")
}

pub fn sync_size_request() -> Vec<u8> {
    encode_packet(DATA_COMMAND, SYNC_SIZE_KEY, &[]).expect("an empty value always fits a packet")
}

/// Bytes of history pending; at 0 only the heart-rate list and today's totals are worth reading.
pub fn decode_sync_size(packet: &Packet) -> Result<u32, Error> {
    u32_at(packet.value_of(DATA_COMMAND, SYNC_SIZE_REPLY_KEY)?, 0)
}

/// Asked before the transfers on watches with ECG (feature 5) when history is pending.
pub fn sync_check_request() -> Vec<u8> {
    encode_packet(SETTINGS_COMMAND, SYNC_CHECK_KEY, &[])
        .expect("an empty value always fits a packet")
}

/// Status 0 lets the sync start; the watch refuses with 1, 2 or others, reasons the facts do not name.
pub fn decode_sync_check(packet: &Packet) -> Result<(), Error> {
    let value = packet.value_of(SETTINGS_COMMAND, SYNC_CHECK_REPLY_KEY)?;
    match value {
        [SYNC_ALLOWED, _, _, _, ..] => Ok(()),
        [status, _, _, _, ..] => Err(Error::Rejected { status: *status }),
        _ => Err(Error::ValueTooShort {
            length: value.len(),
            minimum: SYNC_CHECK_LENGTH,
        }),
    }
}

pub fn sync_request(sync_type: SyncType) -> Vec<u8> {
    encode_packet(DATA_COMMAND, SYNC_KEY, &[sync_type as u8])
        .expect("a one-byte value always fits a packet")
}

/// Answers a transfer whose length matched.
pub fn sync_accepted_request() -> Vec<u8> {
    sync_result(LENGTH_MATCHED)
}

/// Answers a transfer whose length did not match; the vendor SDK then stops the sync.
pub fn sync_rejected_request() -> Vec<u8> {
    sync_result(LENGTH_MISMATCHED)
}

fn sync_result(result: u8) -> Vec<u8> {
    encode_packet(DATA_COMMAND, SYNC_RESULT_KEY, &[result])
        .expect("a one-byte value always fits a packet")
}

/// Collects one transfer: 05/07 opens it, every 05/30 value appends to it and 05/08 closes it with the total.
#[derive(Debug, Default)]
pub struct HistoryReceiver {
    stream: Option<Vec<u8>>,
}

impl HistoryReceiver {
    /// Returns the whole stream once 05/08 confirms its length.
    pub fn push(&mut self, packet: &Packet) -> Result<Option<Vec<u8>>, Error> {
        match (packet.command, packet.key) {
            (DATA_COMMAND, SYNC_START_KEY) => {
                self.stream = Some(Vec::new());
                Ok(None)
            }
            (DATA_COMMAND, SYNC_DATA_KEY) => {
                self.push_raw(&packet.value)?;
                Ok(None)
            }
            (DATA_COMMAND, SYNC_END_KEY) => self.finish(&packet.value).map(Some),
            (command, key) => Err(Error::UnexpectedPacket { command, key }),
        }
    }

    /// Appends stream bytes that came without 05/30 framing.
    pub fn push_raw(&mut self, chunk: &[u8]) -> Result<(), Error> {
        let stream = self.stream.as_mut().ok_or(Error::TransferNotStarted)?;
        stream.extend_from_slice(chunk);
        Ok(())
    }

    /// Between 05/07 and 05/08.
    pub fn is_open(&self) -> bool {
        self.stream.is_some()
    }

    fn finish(&mut self, value: &[u8]) -> Result<Vec<u8>, Error> {
        let stream = self.stream.take().ok_or(Error::TransferNotStarted)?;
        let declared = u32_at(value, 0)?;
        if usize::try_from(declared) != Ok(stream.len()) {
            return Err(Error::TransferLengthMismatch {
                declared,
                received: stream.len(),
            });
        }
        Ok(stream)
    }
}

/// Sync type 254, for watches with feature 540.
pub fn heart_rate_list_request() -> Vec<u8> {
    encode_packet(SETTINGS_COMMAND, HEART_RATE_LIST_KEY, &[])
        .expect("an empty value always fits a packet")
}

/// 5-byte `[packed time][bpm]` records.
pub fn decode_heart_rate_list(packet: &Packet) -> Result<Vec<MeasuredValue>, Error> {
    let value = packet.value_of(SETTINGS_COMMAND, HEART_RATE_LIST_REPLY_KEY)?;
    let (records, remainder) = value.as_chunks::<MEASURED_RECORD_LENGTH>();
    if !remainder.is_empty() {
        return Err(Error::InvalidRecordLength {
            length: value.len(),
            record_length: MEASURED_RECORD_LENGTH,
        });
    }
    Ok(records.iter().map(measured_value).collect())
}

/// Sync type 255.
pub fn today_totals_request() -> Vec<u8> {
    encode_packet(DATA_COMMAND, TODAY_TOTALS_KEY, &[]).expect("an empty value always fits a packet")
}

/// Running totals for today; the reply carries no time, so the vendor app stamps it on receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TodayTotals {
    pub steps: u32,
    /// The vendor app passes it on as metres, but the facts only infer the unit.
    pub distance: u32,
    /// Thousandths of a kilocalorie.
    pub calories: u32,
    /// Only in replies of 32 bytes or more.
    pub active_minutes: Option<u16>,
}

/// Bytes 12-29 hold counters the facts do not name, so they are not decoded.
pub fn decode_today_totals(packet: &Packet) -> Result<TodayTotals, Error> {
    let value = packet.value_of(DATA_COMMAND, TODAY_TOTALS_REPLY_KEY)?;
    if value.len() < TODAY_TOTALS_LENGTH {
        return Err(Error::ValueTooShort {
            length: value.len(),
            minimum: TODAY_TOTALS_LENGTH,
        });
    }
    Ok(TodayTotals {
        steps: u32_at(value, STEPS_OFFSET)?,
        distance: u32_at(value, DISTANCE_OFFSET)?,
        calories: u32_at(value, CALORIES_OFFSET)?,
        active_minutes: value
            .get(ACTIVE_MINUTES_OFFSET..)
            .and_then(<[u8]>::first_chunk)
            .map(|bytes| u16::from_be_bytes(*bytes)),
    })
}

fn u32_at(value: &[u8], offset: usize) -> Result<u32, Error> {
    value
        .get(offset..)
        .and_then(<[u8]>::first_chunk)
        .map(|bytes| u32::from_be_bytes(*bytes))
        .ok_or(Error::ValueTooShort {
            length: value.len(),
            minimum: offset + U32_LENGTH,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::LocalDateTime;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn data(key: u8, value: &[u8]) -> Packet {
        Packet {
            command: DATA_COMMAND,
            key,
            value: value.to_vec(),
        }
    }

    #[test]
    fn builds_the_documented_sync_requests() {
        assert_eq!(
            [
                exit_sleep_request(),
                sync_size_request(),
                sync_check_request(),
                sync_request(SyncType::MeasuredSpo2),
                sync_request(SyncType::Ecg),
                sync_accepted_request(),
                sync_rejected_request(),
                heart_rate_list_request(),
                today_totals_request(),
            ],
            [
                hex("0200390000"),
                hex("0500050000"),
                hex("0200370000"),
                hex("050001000184"),
                hex("050001000107"),
                hex("050020000100"),
                hex("050020000101"),
                hex("0200e10000"),
                hex("0500210000"),
            ]
        );
    }

    fn sync_check(value: &[u8]) -> Packet {
        Packet {
            command: SETTINGS_COMMAND,
            key: SYNC_CHECK_REPLY_KEY,
            value: value.to_vec(),
        }
    }

    #[test]
    fn lets_the_sync_start_on_a_check_of_zero() {
        assert_eq!(decode_sync_check(&sync_check(&[0, 0, 0, 0])), Ok(()));
    }

    #[test]
    fn surfaces_a_refused_sync_check() {
        assert_eq!(
            decode_sync_check(&sync_check(&[2, 0, 0, 0])),
            Err(Error::Rejected { status: 2 })
        );
    }

    #[test]
    fn rejects_a_sync_check_shorter_than_four_bytes() {
        assert_eq!(
            decode_sync_check(&sync_check(&[0, 0, 0])),
            Err(Error::ValueTooShort {
                length: 3,
                minimum: 4
            })
        );
    }

    #[test]
    fn reads_the_pending_history_size() {
        assert_eq!(
            decode_sync_size(&data(SYNC_SIZE_REPLY_KEY, &hex("0001e240"))),
            Ok(123_456)
        );
    }

    #[test]
    fn rejects_a_size_shorter_than_four_bytes() {
        assert_eq!(
            decode_sync_size(&data(SYNC_SIZE_REPLY_KEY, &[0x00, 0x01])),
            Err(Error::ValueTooShort {
                length: 2,
                minimum: 4
            })
        );
    }

    #[test]
    fn joins_raw_stream_bytes_into_the_transfer() {
        let mut receiver = HistoryReceiver::default();
        let _ = receiver.push(&data(SYNC_START_KEY, &[0, 0, 0, 2]));
        let _ = receiver.push_raw(&[0x01, 0x02]);

        assert_eq!(
            receiver.push(&data(SYNC_END_KEY, &[0, 0, 0, 2])),
            Ok(Some(vec![0x01, 0x02]))
        );
    }

    #[test]
    fn rejects_raw_stream_bytes_before_the_transfer_starts() {
        assert_eq!(
            HistoryReceiver::default().push_raw(&[0x01]),
            Err(Error::TransferNotStarted)
        );
    }

    #[test]
    fn joins_the_data_of_a_transfer_once_its_length_matches() {
        let mut receiver = HistoryReceiver::default();
        let packets = [
            data(SYNC_START_KEY, &[0, 0, 0, 3]),
            data(SYNC_DATA_KEY, &[0x01, 0x02]),
            data(SYNC_DATA_KEY, &[0x03]),
            data(SYNC_END_KEY, &[0, 0, 0, 3]),
        ];
        let results: Vec<_> = packets.iter().map(|packet| receiver.push(packet)).collect();

        assert_eq!(
            results,
            vec![
                Ok(None),
                Ok(None),
                Ok(None),
                Ok(Some(vec![0x01, 0x02, 0x03]))
            ]
        );
    }

    #[test]
    fn rejects_data_before_the_transfer_start() {
        assert_eq!(
            HistoryReceiver::default().push(&data(SYNC_DATA_KEY, &[0x01])),
            Err(Error::TransferNotStarted)
        );
    }

    #[test]
    fn rejects_an_end_before_the_transfer_start() {
        assert_eq!(
            HistoryReceiver::default().push(&data(SYNC_END_KEY, &[0, 0, 0, 0])),
            Err(Error::TransferNotStarted)
        );
    }

    #[test]
    fn rejects_a_transfer_whose_total_does_not_match() {
        let mut receiver = HistoryReceiver::default();
        let _ = receiver.push(&data(SYNC_START_KEY, &[]));
        let _ = receiver.push(&data(SYNC_DATA_KEY, &[0x01]));

        assert_eq!(
            receiver.push(&data(SYNC_END_KEY, &[0, 0, 0, 2])),
            Err(Error::TransferLengthMismatch {
                declared: 2,
                received: 1
            })
        );
    }

    #[test]
    fn rejects_a_packet_outside_the_transfer() {
        assert_eq!(
            HistoryReceiver::default().push(&data(SYNC_SIZE_REPLY_KEY, &[])),
            Err(Error::UnexpectedPacket {
                command: DATA_COMMAND,
                key: SYNC_SIZE_REPLY_KEY
            })
        );
    }

    #[test]
    fn reads_the_heart_rate_list() {
        let packet = Packet {
            command: SETTINGS_COMMAND,
            key: HEART_RATE_LIST_REPLY_KEY,
            value: hex("6afa878f486afa88c04b"),
        };
        let at = |minute, second| LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 8,
            minute,
            second,
        };

        assert_eq!(
            decode_heart_rate_list(&packet),
            Ok(vec![
                MeasuredValue {
                    at: at(30, 15),
                    value: 72
                },
                MeasuredValue {
                    at: at(35, 0),
                    value: 75
                },
            ])
        );
    }

    #[test]
    fn rejects_a_heart_rate_list_that_splits_a_record() {
        let packet = Packet {
            command: SETTINGS_COMMAND,
            key: HEART_RATE_LIST_REPLY_KEY,
            value: vec![0; 6],
        };

        assert_eq!(
            decode_heart_rate_list(&packet),
            Err(Error::InvalidRecordLength {
                length: 6,
                record_length: 5
            })
        );
    }

    #[test]
    fn reads_todays_totals_with_active_minutes() {
        let value = hex("00001f40000017700004e3f4000000000000000000000000000000000000002d");

        assert_eq!(
            decode_today_totals(&data(TODAY_TOTALS_REPLY_KEY, &value)),
            Ok(TodayTotals {
                steps: 8_000,
                distance: 6_000,
                calories: 320_500,
                active_minutes: Some(45)
            })
        );
    }

    #[test]
    fn leaves_active_minutes_out_of_a_30_byte_reply() {
        let value = hex("00001f40000017700004e3f4000000000000000000000000000000000000");
        let totals = decode_today_totals(&data(TODAY_TOTALS_REPLY_KEY, &value));

        assert_eq!(totals.map(|totals| totals.active_minutes), Ok(None));
    }

    #[test]
    fn rejects_today_totals_shorter_than_30_bytes() {
        assert_eq!(
            decode_today_totals(&data(TODAY_TOTALS_REPLY_KEY, &[0; 29])),
            Err(Error::ValueTooShort {
                length: 29,
                minimum: 30
            })
        );
    }
}
