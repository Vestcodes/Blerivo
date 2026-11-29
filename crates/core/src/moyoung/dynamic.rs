use super::clock::WatchSeconds;
use super::fields::{require_length, u32_le};
use super::heart_rate::VALID_BPM;
use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{UnixSeconds, UtcOffset};

const DYNAMIC_RECORD_COMMAND: u8 = 0x34;
const LAST_RECORD_INDEX: u8 = 2;
const PACKET_CODES_PER_RECORD: u8 = 16;
const START_PACKET: u8 = 0;
const CONTINUATION_PACKET: u8 = 1;
const LAST_PACKET: u8 = 2;
const START_TIME_OFFSET: usize = 1;
const START_HEADER_LENGTH: usize = 5;
const SECONDS_PER_READING: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynamicPacketKind {
    Start { started_at: WatchSeconds },
    Continuation,
    Last,
}

/// One 0x34 packet of record 0, 1 or 2; `None` marks a minute without a reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicHeartRatePacket {
    pub record: u8,
    pub kind: DynamicPacketKind,
    pub bpm: Vec<Option<u8>>,
}

/// One dynamic (exercise) measurement: one heart rate per minute from its start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicHeartRateRecord {
    pub started_at: WatchSeconds,
    pub bpm: Vec<Option<u8>>,
}

impl DynamicHeartRateRecord {
    /// Joins a start packet and the packets that followed it, in arrival order.
    pub fn from_packets(packets: &[DynamicHeartRatePacket]) -> Result<Self, Error> {
        let Some(DynamicHeartRatePacket {
            kind: DynamicPacketKind::Start { started_at },
            ..
        }) = packets.first()
        else {
            return Err(Error::MissingStartPacket);
        };
        Ok(DynamicHeartRateRecord {
            started_at: *started_at,
            bpm: packets
                .iter()
                .flat_map(|packet| packet.bpm.iter().copied())
                .collect(),
        })
    }

    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let start = self.started_at.instant(offset).ok_or(InstantOutOfRange)?;
        self.bpm
            .iter()
            .zip(0u32..)
            .filter_map(|(bpm, minute)| bpm.map(|bpm| minute_sample(start, minute, bpm)))
            .collect()
    }
}

fn minute_sample(start: UnixSeconds, minute: u32, bpm: u8) -> Result<Sample, InstantOutOfRange> {
    let begins = minute
        .checked_mul(SECONDS_PER_READING)
        .and_then(|seconds| start.0.checked_add(seconds))
        .ok_or(InstantOutOfRange)?;
    let ends = begins
        .checked_add(SECONDS_PER_READING)
        .ok_or(InstantOutOfRange)?;
    Ok(Sample {
        start: UnixSeconds(begins),
        end: UnixSeconds(ends),
        measurement: Measurement::HeartRate { bpm },
    })
}

/// Record 0, 1 or 2 of the last three dynamic measurements; repeat it until the last packet arrives.
pub fn dynamic_heart_rate_request(record: u8) -> Result<Vec<u8>, Error> {
    if record > LAST_RECORD_INDEX {
        return Err(Error::InvalidRecordIndex { index: record });
    }
    encode_frame(DYNAMIC_RECORD_COMMAND, &[record])
}

/// Packet codes 0/16/32 start record 0/1/2 and carry its start time, +1 continue it and +2 end it.
pub fn decode_dynamic_heart_rate_packet(payload: &[u8]) -> Result<DynamicHeartRatePacket, Error> {
    let (&code, after_code) = payload.split_first().ok_or(Error::EmptyPayload)?;
    let record = code / PACKET_CODES_PER_RECORD;
    if record > LAST_RECORD_INDEX {
        return Err(Error::UnknownPacketType { code });
    }
    let (kind, values) = match code % PACKET_CODES_PER_RECORD {
        START_PACKET => {
            require_length(payload, START_HEADER_LENGTH)?;
            let started_at = WatchSeconds(u32_le(payload, START_TIME_OFFSET));
            (
                DynamicPacketKind::Start { started_at },
                &payload[START_HEADER_LENGTH..],
            )
        }
        CONTINUATION_PACKET => (DynamicPacketKind::Continuation, after_code),
        LAST_PACKET => (DynamicPacketKind::Last, after_code),
        _ => return Err(Error::UnknownPacketType { code }),
    };
    Ok(DynamicHeartRatePacket {
        record,
        kind,
        bpm: values
            .iter()
            .map(|bpm| VALID_BPM.contains(bpm).then_some(*bpm))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EIGHT_AM_IN_INDIA: WatchSeconds = WatchSeconds(1_795_910_400);
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn packet(kind: DynamicPacketKind, bpm: Vec<Option<u8>>) -> DynamicHeartRatePacket {
        DynamicHeartRatePacket {
            record: 0,
            kind,
            bpm,
        }
    }

    #[test]
    fn requests_the_third_record() {
        assert_eq!(
            dynamic_heart_rate_request(2),
            Ok(vec![0xFE, 0xEA, 0x10, 0x06, 0x34, 0x02])
        );
    }

    #[test]
    fn rejects_a_record_beyond_the_third() {
        assert_eq!(
            dynamic_heart_rate_request(3),
            Err(Error::InvalidRecordIndex { index: 3 })
        );
    }

    #[test]
    fn reads_a_start_packet_with_its_time_and_rates_from_byte_5() {
        let packet = decode_dynamic_heart_rate_packet(&[16, 0x00, 0x6B, 0x0B, 0x6B, 90, 0]);

        assert_eq!(
            packet,
            Ok(DynamicHeartRatePacket {
                record: 1,
                kind: DynamicPacketKind::Start {
                    started_at: EIGHT_AM_IN_INDIA
                },
                bpm: vec![Some(90), None]
            })
        );
    }

    #[test]
    fn reads_a_continuation_packet_from_byte_1() {
        let packet = decode_dynamic_heart_rate_packet(&[33, 95]);

        assert_eq!(
            packet,
            Ok(DynamicHeartRatePacket {
                record: 2,
                kind: DynamicPacketKind::Continuation,
                bpm: vec![Some(95)]
            })
        );
    }

    #[test]
    fn reads_code_2_as_the_last_packet() {
        let packet = decode_dynamic_heart_rate_packet(&[2, 95]);

        assert_eq!(
            packet.map(|packet| packet.kind),
            Ok(DynamicPacketKind::Last)
        );
    }

    #[test]
    fn rejects_a_packet_code_of_a_fourth_record() {
        assert_eq!(
            decode_dynamic_heart_rate_packet(&[48, 95]),
            Err(Error::UnknownPacketType { code: 48 })
        );
    }

    #[test]
    fn rejects_an_undocumented_packet_kind() {
        assert_eq!(
            decode_dynamic_heart_rate_packet(&[3, 95]),
            Err(Error::UnknownPacketType { code: 3 })
        );
    }

    #[test]
    fn rejects_a_start_packet_without_its_whole_time() {
        assert_eq!(
            decode_dynamic_heart_rate_packet(&[0, 0x00, 0x6B]),
            Err(Error::PayloadTooShort {
                length: 3,
                minimum: 5
            })
        );
    }

    #[test]
    fn rejects_an_empty_packet() {
        assert_eq!(
            decode_dynamic_heart_rate_packet(&[]),
            Err(Error::EmptyPayload)
        );
    }

    #[test]
    fn joins_packets_after_the_start_in_arrival_order() {
        let packets = [
            packet(
                DynamicPacketKind::Start {
                    started_at: EIGHT_AM_IN_INDIA,
                },
                vec![Some(90)],
            ),
            packet(DynamicPacketKind::Last, vec![None, Some(95)]),
        ];

        assert_eq!(
            DynamicHeartRateRecord::from_packets(&packets),
            Ok(DynamicHeartRateRecord {
                started_at: EIGHT_AM_IN_INDIA,
                bpm: vec![Some(90), None, Some(95)]
            })
        );
    }

    #[test]
    fn rejects_packets_that_do_not_open_with_a_start() {
        let packets = [packet(DynamicPacketKind::Last, vec![Some(95)])];

        assert_eq!(
            DynamicHeartRateRecord::from_packets(&packets),
            Err(Error::MissingStartPacket)
        );
    }

    #[test]
    fn places_one_reading_per_minute_from_the_start() {
        let record = DynamicHeartRateRecord {
            started_at: EIGHT_AM_IN_INDIA,
            bpm: vec![Some(90), None, Some(95)],
        };

        assert_eq!(
            record.samples(INDIA),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_919_400),
                    end: UnixSeconds(1_795_919_460),
                    measurement: Measurement::HeartRate { bpm: 90 },
                },
                Sample {
                    start: UnixSeconds(1_795_919_520),
                    end: UnixSeconds(1_795_919_580),
                    measurement: Measurement::HeartRate { bpm: 95 },
                },
            ])
        );
    }
}
