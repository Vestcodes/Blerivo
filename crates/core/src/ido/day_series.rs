use super::Error;
use super::bytes::{byte_at, date_at, items_at, size_at, u32_at};
use crate::time::LocalDate;

const DATE_OFFSET: usize = 0;
const START_TIME_OFFSET: usize = 4;
const ITEM_LENGTH: usize = 2;
const SPO2_LAYOUT: SeriesLayout = SeriesLayout {
    data_size_offset: 9,
    head_length: 13,
};
const HRV_LAYOUT: SeriesLayout = SeriesLayout {
    data_size_offset: 8,
    head_length: 22,
};
const HEART_RATE_LAYOUT: SeriesLayout = SeriesLayout {
    data_size_offset: 25,
    head_length: 29,
};
const RESTING_HEART_RATE_OFFSET: usize = 9;
const ZONES_OFFSET: usize = 10;
const ZONE_LENGTH: usize = 3;
const ZONE_COUNT: usize = 5;

/// `offset_from_previous` counts in the unit of the day's raw start time, which the vendor does not state;
/// gaps are padded with items of offset FF and value 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesItem {
    pub offset_from_previous: u8,
    pub value: u8,
}

/// `raw_start_time` places the first item in a unit the vendor does not state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySeries {
    pub date: LocalDate,
    pub raw_start_time: u32,
    pub items: Vec<SeriesItem>,
}

/// The vendor does not state the unit of `threshold`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateZone {
    pub threshold: u8,
    pub minutes: u16,
}

/// Item values are beats per minute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateDay {
    pub date: LocalDate,
    pub raw_start_time: u32,
    pub resting_bpm: u8,
    pub zones: Vec<HeartRateZone>,
    pub items: Vec<SeriesItem>,
}

struct SeriesLayout {
    data_size_offset: usize,
    head_length: usize,
}

/// Data type 1; item values are SpO2 percent.
pub fn decode_spo2_day(record: &[u8]) -> Result<DaySeries, Error> {
    day_series(record, &SPO2_LAYOUT)
}

/// Data type 2, laid out as SpO2; the vendor app shows the values as stress.
pub fn decode_stress_day(record: &[u8]) -> Result<DaySeries, Error> {
    day_series(record, &SPO2_LAYOUT)
}

/// Data type 16; item values are milliseconds of an HRV measure the vendor does not name.
pub fn decode_hrv_day(record: &[u8]) -> Result<DaySeries, Error> {
    day_series(record, &HRV_LAYOUT)
}

/// Data type 3 in its base layout; the variant with high and low alarms hangs on an unmapped function-table bit.
pub fn decode_heart_rate_day(record: &[u8]) -> Result<HeartRateDay, Error> {
    let zones = items_at::<ZONE_LENGTH>(record, ZONES_OFFSET, ZONE_COUNT * ZONE_LENGTH)?
        .iter()
        .map(|&[threshold, minutes_low, minutes_high]| HeartRateZone {
            threshold,
            minutes: u16::from_le_bytes([minutes_low, minutes_high]),
        })
        .collect();
    Ok(HeartRateDay {
        date: date_at(record, DATE_OFFSET)?,
        raw_start_time: u32_at(record, START_TIME_OFFSET)?,
        resting_bpm: byte_at(record, RESTING_HEART_RATE_OFFSET)?,
        zones,
        items: series_items(record, &HEART_RATE_LAYOUT)?,
    })
}

fn day_series(record: &[u8], layout: &SeriesLayout) -> Result<DaySeries, Error> {
    Ok(DaySeries {
        date: date_at(record, DATE_OFFSET)?,
        raw_start_time: u32_at(record, START_TIME_OFFSET)?,
        items: series_items(record, layout)?,
    })
}

fn series_items(record: &[u8], layout: &SeriesLayout) -> Result<Vec<SeriesItem>, Error> {
    let data_size = size_at(record, layout.data_size_offset)?;
    let items = items_at::<ITEM_LENGTH>(record, layout.head_length, data_size)?;
    Ok(items
        .iter()
        .map(|&[offset_from_previous, value]| SeriesItem {
            offset_from_previous,
            value,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026: [u8; 4] = [0xEA, 0x07, 0x0B, 0x1D];
    const START_TIME_480: [u8; 4] = [0xE0, 0x01, 0x00, 0x00];

    fn date() -> LocalDate {
        LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        }
    }

    fn spo2_record(data_size: u8, items: &[u8]) -> Vec<u8> {
        [
            &NOVEMBER_29_2026[..],
            &START_TIME_480,
            &[0x01, data_size, 0x00, 0x00, 0x00],
            items,
        ]
        .concat()
    }

    fn items(pairs: &[(u8, u8)]) -> Vec<SeriesItem> {
        pairs
            .iter()
            .map(|&(offset_from_previous, value)| SeriesItem {
                offset_from_previous,
                value,
            })
            .collect()
    }

    #[test]
    fn decodes_an_spo2_day() {
        let record = spo2_record(4, &[0x00, 97, 0x05, 98]);

        assert_eq!(
            decode_spo2_day(&record),
            Ok(DaySeries {
                date: date(),
                raw_start_time: 480,
                items: items(&[(0, 97), (5, 98)]),
            })
        );
    }

    #[test]
    fn reads_items_only_as_far_as_the_data_size() {
        let record = spo2_record(2, &[0x00, 97, 0x05, 98]);

        assert_eq!(
            decode_stress_day(&record).map(|day| day.items),
            Ok(items(&[(0, 97)]))
        );
    }

    #[test]
    fn rejects_a_data_size_beyond_the_record() {
        let record = spo2_record(6, &[0x00, 97, 0x05, 98]);

        assert_eq!(
            decode_spo2_day(&record),
            Err(Error::PayloadTooShort {
                length: 17,
                needed: 19
            })
        );
    }

    #[test]
    fn decodes_an_hrv_day_after_its_22_byte_head() {
        let record = [
            &NOVEMBER_29_2026[..],
            &START_TIME_480,
            &[0x02, 0x00, 0x00, 0x00],
            &[0; 10],
            &[0x00, 45],
        ]
        .concat();

        assert_eq!(
            decode_hrv_day(&record),
            Ok(DaySeries {
                date: date(),
                raw_start_time: 480,
                items: items(&[(0, 45)]),
            })
        );
    }

    #[test]
    fn decodes_a_heart_rate_day_with_resting_rate_and_zones() {
        let zones = [
            100, 0x0A, 0x00, 120, 0x14, 0x00, 140, 0x1E, 0x00, 160, 0x28, 0x00, 180, 0x2C, 0x01,
        ];
        let record = [
            &NOVEMBER_29_2026[..],
            &START_TIME_480,
            &[0x03, 58],
            &zones,
            &[0x02, 0x00, 0x00, 0x00],
            &[0x00, 72],
        ]
        .concat();
        let expected_zones = [(100, 10), (120, 20), (140, 30), (160, 40), (180, 300)]
            .into_iter()
            .map(|(threshold, minutes)| HeartRateZone { threshold, minutes })
            .collect();

        assert_eq!(
            decode_heart_rate_day(&record),
            Ok(HeartRateDay {
                date: date(),
                raw_start_time: 480,
                resting_bpm: 58,
                zones: expected_zones,
                items: items(&[(0, 72)]),
            })
        );
    }
}
