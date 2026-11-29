use super::Error;
use super::bytes::{byte_at, date_at, u16_at, u32_at};
use super::packets::{first_items, packet, packets_from};
use crate::readings::{InstantOutOfRange, Sample, StepSample, slot_samples};
use crate::time::{LocalDate, LocalDay, MinuteOfDay, UtcOffset};

const HEADER_SERIAL: u8 = 1;
const SUMMARY_SERIAL: u8 = 2;
const FIRST_ITEM_SERIAL: u8 = 3;
const DATE_OFFSET: usize = 2;
const FIRST_SLOT_OFFSET: usize = 6;
const SLOT_MINUTES_OFFSET: usize = 8;
const ITEM_COUNT_OFFSET: usize = 9;
const TOTAL_STEPS_OFFSET: usize = 2;
const TOTAL_CALORIES_OFFSET: usize = 6;
const TOTAL_DISTANCE_OFFSET: usize = 10;
const TOTAL_ACTIVE_TIME_OFFSET: usize = 14;
const ITEMS_OFFSET: usize = 2;
const ITEM_LENGTH: usize = 5;

const MODE_BITS: BitField = BitField { shift: 0, width: 2 };
const STEPS_BITS: BitField = BitField {
    shift: 2,
    width: 12,
};
const ACTIVE_TIME_BITS: BitField = BitField {
    shift: 14,
    width: 4,
};
const CALORIES_BITS: BitField = BitField {
    shift: 18,
    width: 10,
};
const DISTANCE_BITS: BitField = BitField {
    shift: 28,
    width: 12,
};

/// One slot of a steps day, packed as a 40-bit value; the vendor states no unit for active time, calories or
/// distance, nor a meaning for the two mode bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepSlot {
    pub mode_bits: u8,
    pub steps: u16,
    pub raw_active_time: u8,
    pub raw_calories: u16,
    pub raw_distance: u16,
}

/// Slots of `slot_minutes` from `first_slot_at`. NoiseFit reads the calorie and distance totals as kcal and
/// metres; the vendor states no unit for any of the three raw totals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepsDay {
    pub date: LocalDate,
    pub first_slot_at: MinuteOfDay,
    pub slot_minutes: u8,
    pub total_steps: u32,
    pub raw_total_calories: u32,
    pub raw_total_distance: u32,
    pub raw_total_active_time: u32,
    pub slots: Vec<StepSlot>,
}

impl StepsDay {
    /// One step count per slot; the watch keeps local time, so `offset` is the one in force that day.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let readings = (0u32..)
            .zip(&self.slots)
            .map(|(index, slot)| self.step_sample(index, slot))
            .collect::<Result<Vec<_>, _>>()?;
        let day = LocalDay {
            date: self.date,
            offset,
        };
        slot_samples(day, &readings, u16::from(self.slot_minutes))
    }

    fn step_sample(&self, index: u32, slot: &StepSlot) -> Result<StepSample, InstantOutOfRange> {
        let minute = u32::from(self.first_slot_at.0) + index * u32::from(self.slot_minutes);
        let starts_at = u16::try_from(minute).map_err(|_| InstantOutOfRange)?;
        Ok(StepSample {
            starts_at: MinuteOfDay(starts_at),
            steps: slot.steps,
        })
    }
}

struct BitField {
    shift: u32,
    width: u32,
}

impl BitField {
    fn read(&self, value: u64) -> u64 {
        (value >> self.shift) & ((1 << self.width) - 1)
    }
}

/// The payloads of one 08 03 or 08 05 day, from serial 1 up to the 08 EE frame.
pub fn decode_steps_day(packets: &[Vec<u8>]) -> Result<StepsDay, Error> {
    let header = packet(packets, HEADER_SERIAL)?;
    let summary = packet(packets, SUMMARY_SERIAL)?;
    let item_regions = packets_from(packets, FIRST_ITEM_SERIAL)
        .map(|packet| packet.get(ITEMS_OFFSET..).unwrap_or_default());
    let item_count = usize::from(byte_at(header, ITEM_COUNT_OFFSET)?);
    let slots = first_items::<ITEM_LENGTH>(item_regions, item_count)?
        .into_iter()
        .map(step_slot)
        .collect();
    Ok(StepsDay {
        date: date_at(header, DATE_OFFSET)?,
        first_slot_at: MinuteOfDay(u16_at(header, FIRST_SLOT_OFFSET)?),
        slot_minutes: byte_at(header, SLOT_MINUTES_OFFSET)?,
        total_steps: u32_at(summary, TOTAL_STEPS_OFFSET)?,
        raw_total_calories: u32_at(summary, TOTAL_CALORIES_OFFSET)?,
        raw_total_distance: u32_at(summary, TOTAL_DISTANCE_OFFSET)?,
        raw_total_active_time: u32_at(summary, TOTAL_ACTIVE_TIME_OFFSET)?,
        slots,
    })
}

fn step_slot(item: [u8; ITEM_LENGTH]) -> StepSlot {
    let mut wide = [0; 8];
    wide[..ITEM_LENGTH].copy_from_slice(&item);
    let value = u64::from_le_bytes(wide);
    StepSlot {
        mode_bits: MODE_BITS.read(value) as u8,
        steps: STEPS_BITS.read(value) as u16,
        raw_active_time: ACTIVE_TIME_BITS.read(value) as u8,
        raw_calories: CALORIES_BITS.read(value) as u16,
        raw_distance: DISTANCE_BITS.read(value) as u16,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::time::UnixSeconds;

    const HEADER: [u8; 18] = [
        0x01, 0x09, 0xEA, 0x07, 0x0B, 0x1D, 0x68, 0x01, 0x0F, 0x04, 0x04, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];
    const SUMMARY: [u8; 18] = [
        0x02, 0x10, 0xD2, 0x04, 0x00, 0x00, 0x38, 0x00, 0x00, 0x00, 0x7A, 0x03, 0x00, 0x00, 0x1E,
        0x00, 0x00, 0x00,
    ];
    const ITEMS_3: [u8; 18] = [
        0x03, 0x0F, 0xE1, 0x41, 0x1D, 0x50, 0x05, 0xFC, 0xFF, 0xFF, 0xFF, 0xFF, 0x02, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];
    const ITEMS_4: [u8; 18] = [
        0x04, 0x05, 0xB3, 0x44, 0x32, 0x20, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00,
    ];

    fn packets() -> Vec<Vec<u8>> {
        [HEADER, SUMMARY, ITEMS_3, ITEMS_4]
            .iter()
            .map(|packet| packet.to_vec())
            .collect()
    }

    #[test]
    fn decodes_a_day_with_its_totals_and_every_slot() {
        assert_eq!(
            decode_steps_day(&packets()),
            Ok(StepsDay {
                date: LocalDate {
                    year: 2026,
                    month: 11,
                    day: 29,
                },
                first_slot_at: MinuteOfDay(360),
                slot_minutes: 15,
                total_steps: 1234,
                raw_total_calories: 56,
                raw_total_distance: 890,
                raw_total_active_time: 30,
                slots: vec![
                    StepSlot {
                        mode_bits: 1,
                        steps: 120,
                        raw_active_time: 5,
                        raw_calories: 7,
                        raw_distance: 85,
                    },
                    StepSlot {
                        mode_bits: 0,
                        steps: 4095,
                        raw_active_time: 15,
                        raw_calories: 1023,
                        raw_distance: 4095,
                    },
                    StepSlot {
                        mode_bits: 2,
                        steps: 0,
                        raw_active_time: 0,
                        raw_calories: 0,
                        raw_distance: 0,
                    },
                    StepSlot {
                        mode_bits: 3,
                        steps: 300,
                        raw_active_time: 9,
                        raw_calories: 12,
                        raw_distance: 210,
                    },
                ],
            })
        );
    }

    #[test]
    fn turns_each_slot_into_a_step_count_from_the_first_slot_minute() {
        let india = UtcOffset { minutes: 330 };
        let expected: Vec<Sample> = [
            (1_795_912_200, 1_795_913_100, 120),
            (1_795_913_100, 1_795_914_000, 4095),
            (1_795_914_000, 1_795_914_900, 0),
            (1_795_914_900, 1_795_915_800, 300),
        ]
        .into_iter()
        .map(|(start, end, steps)| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::StepCount(steps),
        })
        .collect();

        assert_eq!(
            decode_steps_day(&packets()).unwrap().samples(india),
            Ok(expected)
        );
    }

    #[test]
    fn rejects_a_slot_beyond_the_minute_range() {
        let day = StepsDay {
            first_slot_at: MinuteOfDay(u16::MAX),
            ..decode_steps_day(&packets()).unwrap()
        };

        assert_eq!(
            day.samples(UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }

    #[test]
    fn rejects_a_day_without_its_summary() {
        let mut packets = packets();
        packets.remove(1);

        assert_eq!(
            decode_steps_day(&packets),
            Err(Error::MissingPacket { serial: 2 })
        );
    }

    #[test]
    fn rejects_a_day_missing_an_item_packet() {
        let mut packets = packets();
        packets.pop();

        assert_eq!(
            decode_steps_day(&packets),
            Err(Error::MissingItems {
                expected: 4,
                actual: 3
            })
        );
    }
}
