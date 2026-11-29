use super::Error;
use super::bytes::{byte_at, date_at, u16_at};
use super::packets::{first_items, item_packets, packet};
use crate::time::{LocalDate, MinuteOfDay};

const HEADER_SERIAL: u8 = 1;
const ZONES_SERIAL: u8 = 2;
const DATE_OFFSET: usize = 2;
const FIRST_MINUTE_OFFSET: usize = 6;
const RESTING_OFFSET: usize = 8;
const ITEM_COUNT_OFFSET: usize = 9;
const PAIR_BYTES_OFFSET: usize = 1;
const PAIRS_OFFSET: usize = 2;
const PAIR_LENGTH: usize = 2;

const WARM_UP: ZoneOffsets = ZoneOffsets {
    threshold: 11,
    minutes: 12,
};
const BURN_FAT: ZoneOffsets = ZoneOffsets {
    threshold: 2,
    minutes: 5,
};
const AEROBIC: ZoneOffsets = ZoneOffsets {
    threshold: 3,
    minutes: 7,
};
const ANAEROBIC: ZoneOffsets = ZoneOffsets {
    threshold: 14,
    minutes: 15,
};
const LIMIT: ZoneOffsets = ZoneOffsets {
    threshold: 4,
    minutes: 9,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateZone {
    pub threshold_bpm: u8,
    pub minutes: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateZones {
    pub warm_up: HeartRateZone,
    pub burn_fat: HeartRateZone,
    pub aerobic: HeartRateZone,
    pub anaerobic: HeartRateZone,
    pub limit: HeartRateZone,
}

/// Whether the offset counts from the day's first minute or from the previous pair is open, so pairs stay raw and
/// those with bpm 0 are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRatePair {
    pub offset_minutes: u8,
    pub bpm: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateDay {
    pub date: LocalDate,
    pub first_minute: MinuteOfDay,
    pub resting_bpm: u8,
    pub zones: HeartRateZones,
    pub pairs: Vec<HeartRatePair>,
}

struct ZoneOffsets {
    threshold: usize,
    minutes: usize,
}

/// The payloads of one 08 07 or 08 08 day, from serial 1 up to the 08 EE frame.
pub fn decode_heart_rate_day(packets: &[Vec<u8>]) -> Result<HeartRateDay, Error> {
    let header = packet(packets, HEADER_SERIAL)?;
    let zones = packet(packets, ZONES_SERIAL)?;
    let pair_regions = item_packets(packets)
        .map(pair_region)
        .collect::<Result<Vec<_>, _>>()?;
    let item_count = usize::from(u16_at(header, ITEM_COUNT_OFFSET)?);
    let pairs = first_items::<PAIR_LENGTH>(pair_regions.into_iter(), item_count)?
        .into_iter()
        .map(|[offset_minutes, bpm]| HeartRatePair {
            offset_minutes,
            bpm,
        })
        .collect();
    Ok(HeartRateDay {
        date: date_at(header, DATE_OFFSET)?,
        first_minute: MinuteOfDay(u16_at(header, FIRST_MINUTE_OFFSET)?),
        resting_bpm: byte_at(header, RESTING_OFFSET)?,
        zones: HeartRateZones {
            warm_up: zone(zones, &WARM_UP)?,
            burn_fat: zone(zones, &BURN_FAT)?,
            aerobic: zone(zones, &AEROBIC)?,
            anaerobic: zone(zones, &ANAEROBIC)?,
            limit: zone(zones, &LIMIT)?,
        },
        pairs,
    })
}

/// Byte 1 of an item packet counts its pair bytes.
fn pair_region(packet: &[u8]) -> Result<&[u8], Error> {
    let end = PAIRS_OFFSET + usize::from(byte_at(packet, PAIR_BYTES_OFFSET)?);
    packet.get(PAIRS_OFFSET..end).ok_or(Error::PayloadTooShort {
        length: packet.len(),
        needed: end,
    })
}

fn zone(packet: &[u8], offsets: &ZoneOffsets) -> Result<HeartRateZone, Error> {
    Ok(HeartRateZone {
        threshold_bpm: byte_at(packet, offsets.threshold)?,
        minutes: u16_at(packet, offsets.minutes)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: [u8; 18] = [
        0x01, 0x0A, 0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x3A, 0x09, 0x00, 0x04, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];
    const ZONES: [u8; 18] = [
        0x02, 0x0F, 0x6E, 0x82, 0xAA, 0x2D, 0x00, 0x14, 0x00, 0x02, 0x00, 0x5F, 0x3C, 0x00, 0x96,
        0x05, 0x00, 0x00,
    ];
    const PAIRS_3: [u8; 18] = [
        0x03, 0x10, 0x05, 0x3E, 0x05, 0x40, 0x05, 0x00, 0x05, 0x46, 0x05, 0x47, 0x05, 0x48, 0x05,
        0x49, 0x05, 0x4A,
    ];
    const PAIRS_4: [u8; 18] = [
        0x04, 0x02, 0x05, 0x42, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];

    fn packets() -> Vec<Vec<u8>> {
        [HEADER, ZONES, PAIRS_3, PAIRS_4]
            .iter()
            .map(|packet| packet.to_vec())
            .collect()
    }

    fn zone(threshold_bpm: u8, minutes: u16) -> HeartRateZone {
        HeartRateZone {
            threshold_bpm,
            minutes,
        }
    }

    #[test]
    fn decodes_the_header_and_every_zone() {
        let day = decode_heart_rate_day(&packets()).unwrap();

        assert_eq!(
            (day.date, day.first_minute, day.resting_bpm, day.zones),
            (
                LocalDate {
                    year: 2026,
                    month: 11,
                    day: 29
                },
                MinuteOfDay(0),
                58,
                HeartRateZones {
                    warm_up: zone(95, 60),
                    burn_fat: zone(110, 45),
                    aerobic: zone(130, 20),
                    anaerobic: zone(150, 5),
                    limit: zone(170, 2),
                }
            )
        );
    }

    #[test]
    fn reads_only_the_counted_pair_bytes_of_each_packet() {
        let bpm: Vec<u8> = decode_heart_rate_day(&packets())
            .unwrap()
            .pairs
            .iter()
            .map(|pair| pair.bpm)
            .collect();

        assert_eq!(bpm, vec![62, 64, 0, 70, 71, 72, 73, 74, 66]);
    }

    #[test]
    fn rejects_a_packet_shorter_than_its_pair_bytes() {
        let mut packets = packets();
        packets[3].truncate(3);

        assert_eq!(
            decode_heart_rate_day(&packets),
            Err(Error::PayloadTooShort {
                length: 3,
                needed: 4
            })
        );
    }
}
