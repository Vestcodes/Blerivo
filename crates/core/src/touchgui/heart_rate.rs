use super::Error;
use super::bytes::{byte_at, date_at, u16_at};
use super::packets::{counted_bytes, first_items, packet, packets_from};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDate, LocalDay, MinuteOfDay, UtcOffset};

const HEADER_SERIAL: u8 = 1;
const ZONES_SERIAL: u8 = 2;
const FIRST_PAIRS_SERIAL: u8 = 3;
const DATE_OFFSET: usize = 2;
const FIRST_MINUTE_OFFSET: usize = 6;
const RESTING_OFFSET: usize = 8;
const ITEM_COUNT_OFFSET: usize = 9;
const PAIR_LENGTH: usize = 2;
const NO_READING: u8 = 0;
const MINUTES_PER_DAY: u32 = 24 * 60;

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

/// The offset counts minutes from the previous pair; pairs stay raw and those with bpm 0 are kept.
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

impl HeartRateDay {
    /// Each pair lies `offset_minutes` after the previous one, the first after `first_minute`; bpm 0 is no reading
    /// but its offset still counts. The resting rate follows, spanning the record's local day.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.date,
            offset,
        };
        let mut samples = self.heart_rate_samples(day)?;
        samples.extend(self.resting_sample(day)?);
        Ok(samples)
    }

    fn heart_rate_samples(&self, day: LocalDay) -> Result<Vec<Sample>, InstantOutOfRange> {
        let minutes_after_midnight =
            self.pairs
                .iter()
                .scan(u32::from(self.first_minute.0), |minute, pair| {
                    *minute += u32::from(pair.offset_minutes);
                    Some((*minute, pair.bpm))
                });
        minutes_after_midnight
            .filter(|(_, bpm)| *bpm != NO_READING)
            .map(|(minute, bpm)| {
                let at = day.instant(minute).ok_or(InstantOutOfRange)?;
                Ok(Sample {
                    start: at,
                    end: at,
                    measurement: Measurement::HeartRate { bpm },
                })
            })
            .collect()
    }

    /// The header's resting rate describes the whole day; 0 is read as none.
    fn resting_sample(&self, day: LocalDay) -> Result<Option<Sample>, InstantOutOfRange> {
        if self.resting_bpm == NO_READING {
            return Ok(None);
        }
        Ok(Some(Sample {
            start: day.instant(0).ok_or(InstantOutOfRange)?,
            end: day.instant(MINUTES_PER_DAY).ok_or(InstantOutOfRange)?,
            measurement: Measurement::RestingHeartRate {
                bpm: self.resting_bpm,
            },
        }))
    }
}

struct ZoneOffsets {
    threshold: usize,
    minutes: usize,
}

/// The payloads of one 08 07 or 08 08 day, from serial 1 up to the 08 EE frame.
pub fn decode_heart_rate_day(packets: &[Vec<u8>]) -> Result<HeartRateDay, Error> {
    let header = packet(packets, HEADER_SERIAL)?;
    let zones = packet(packets, ZONES_SERIAL)?;
    let pair_regions = packets_from(packets, FIRST_PAIRS_SERIAL)
        .map(counted_bytes)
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

fn zone(packet: &[u8], offsets: &ZoneOffsets) -> Result<HeartRateZone, Error> {
    Ok(HeartRateZone {
        threshold_bpm: byte_at(packet, offsets.threshold)?,
        minutes: u16_at(packet, offsets.minutes)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, UnixSeconds};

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

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };

    fn day_of(first_minute: u16, pairs: &[(u8, u8)]) -> HeartRateDay {
        let zone = zone(0, 0);
        HeartRateDay {
            date: NOVEMBER_29_2026,
            first_minute: MinuteOfDay(first_minute),
            resting_bpm: 0,
            zones: HeartRateZones {
                warm_up: zone,
                burn_fat: zone,
                aerobic: zone,
                anaerobic: zone,
                limit: zone,
            },
            pairs: pairs
                .iter()
                .map(|&(offset_minutes, bpm)| HeartRatePair {
                    offset_minutes,
                    bpm,
                })
                .collect(),
        }
    }

    fn heart_rate(seconds: u32, bpm: u8) -> Sample {
        Sample {
            start: UnixSeconds(seconds),
            end: UnixSeconds(seconds),
            measurement: Measurement::HeartRate { bpm },
        }
    }

    #[test]
    fn adds_each_offset_to_the_previous_sample_and_the_first_to_the_first_minute() {
        let day = day_of(360, &[(10, 62), (15, 64), (30, 70)]);

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![
                heart_rate(1_795_912_800, 62),
                heart_rate(1_795_913_700, 64),
                heart_rate(1_795_915_500, 70),
            ])
        );
    }

    #[test]
    fn carries_the_offset_of_a_dropped_zero_reading_into_the_next_sample() {
        let day = day_of(360, &[(10, 62), (5, 0), (15, 64)]);

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![
                heart_rate(1_795_912_800, 62),
                heart_rate(1_795_914_000, 64),
            ])
        );
    }

    #[test]
    fn gives_nothing_for_a_day_of_zero_readings() {
        assert_eq!(day_of(0, &[(5, 0), (5, 0)]).samples(INDIA), Ok(Vec::new()));
    }

    #[test]
    fn spans_the_local_day_with_the_resting_rate() {
        let mut day = day_of(0, &[]);
        day.resting_bpm = 58;

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_890_600),
                end: UnixSeconds(1_795_977_000),
                measurement: Measurement::RestingHeartRate { bpm: 58 },
            }])
        );
    }

    #[test]
    fn rejects_a_day_past_2106() {
        let mut day = day_of(0, &[(5, 60)]);
        day.date.year = 2200;

        assert_eq!(day.samples(INDIA), Err(InstantOutOfRange));
    }
}
