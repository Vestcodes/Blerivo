use std::ops::RangeInclusive;

use super::Error;
use super::bytes::{byte_at, date_at, items_at, size_at, u32_at};
use super::item_clock::{ItemClock, TimeUnit, reading_at};
use crate::readings::{InstantOutOfRange, Measurement, Sample, day_long_sample};
use crate::time::{LocalDate, LocalDay, UnixSeconds, UtcOffset};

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
const LOWEST_SPO2_PERCENT: u8 = 60;
const LOWEST_STRESS_SCORE: u8 = 1;
const HIGHEST_STRESS_SCORE: u8 = 100;
const HRV_MILLISECONDS: RangeInclusive<u8> = 1..=200;
const NO_RESTING_HEART_RATE: u8 = 0;
const GAP_FILLER_OFFSET: u8 = 0xFF;
const GAP_FILLER_VALUE: u8 = 0;

/// `offset_from_previous` counts in the unit of its record's start time; gaps are bridged with items of offset FF
/// and value 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesItem {
    pub offset_from_previous: u8,
    pub value: u8,
}

impl SeriesItem {
    fn is_reading(&self) -> bool {
        (self.offset_from_previous, self.value) != (GAP_FILLER_OFFSET, GAP_FILLER_VALUE)
    }
}

/// The first item lies its offset after `start_minute` of the local day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySeries {
    pub date: LocalDate,
    pub start_minute: u32,
    pub items: Vec<SeriesItem>,
}

/// The vendor does not state the unit of `threshold`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateZone {
    pub threshold: u8,
    pub minutes: u16,
}

/// Item values are beats per minute; the first item lies its offset after `start_second` of the local day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateDay {
    pub date: LocalDate,
    pub start_second: u32,
    pub resting_bpm: u8,
    pub zones: Vec<HeartRateZone>,
    pub items: Vec<SeriesItem>,
}

impl HeartRateDay {
    /// One instant reading per item, offsets counting seconds, then the day's resting rate.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.date,
            offset,
        };
        let clock = ItemClock::starting(day, self.start_second, TimeUnit::SECONDS)?;
        let mut samples: Vec<Sample> = timed_readings(&self.items, clock)?
            .into_iter()
            .map(|(at, bpm)| reading_at(at, Measurement::HeartRate { bpm }))
            .collect();
        samples.extend(self.resting_sample(day)?);
        Ok(samples)
    }

    /// The head's resting rate over its local day; 0 is no rate.
    fn resting_sample(&self, day: LocalDay) -> Result<Option<Sample>, InstantOutOfRange> {
        if self.resting_bpm == NO_RESTING_HEART_RATE {
            return Ok(None);
        }
        day_long_sample(
            day,
            Measurement::RestingHeartRate {
                bpm: self.resting_bpm,
            },
        )
        .map(Some)
    }
}

struct SeriesLayout {
    data_size_offset: usize,
    head_length: usize,
}

/// Data type 1; item values are SpO2 percent.
pub fn decode_spo2_day(record: &[u8]) -> Result<DaySeries, Error> {
    day_series(record, &SPO2_LAYOUT)
}

/// An SpO2 day as one instant reading per item; offsets count minutes, and the vendor app keeps only 60 % and up.
pub fn spo2_samples(day: &DaySeries, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
    minute_samples(day, offset, |percent| {
        (percent >= LOWEST_SPO2_PERCENT).then_some(Measurement::OxygenSaturation { percent })
    })
}

/// A stress day as one instant reading per item; offsets count minutes, and a score outside 1 to 100 is no score.
pub fn stress_samples(
    day: &DaySeries,
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    minute_samples(day, offset, |score| {
        (LOWEST_STRESS_SCORE..=HIGHEST_STRESS_SCORE)
            .contains(&score)
            .then_some(Measurement::Stress { score })
    })
}

fn minute_samples(
    day: &DaySeries,
    offset: UtcOffset,
    measurement: impl Fn(u8) -> Option<Measurement>,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let local_day = LocalDay {
        date: day.date,
        offset,
    };
    let clock = ItemClock::starting(local_day, day.start_minute, TimeUnit::MINUTES)?;
    let samples = timed_readings(&day.items, clock)?
        .into_iter()
        .filter_map(|(at, value)| measurement(value).map(|found| reading_at(at, found)))
        .collect();
    Ok(samples)
}

/// An HRV day as one instant reading per item; offsets count minutes, and the vendor app keeps only 1 to 200 ms.
pub fn hrv_samples(day: &DaySeries, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
    minute_samples(day, offset, |milliseconds| {
        HRV_MILLISECONDS
            .contains(&milliseconds)
            .then_some(Measurement::HeartRateVariability {
                milliseconds: u16::from(milliseconds),
            })
    })
}

/// Data type 2, laid out as SpO2; item values are 0 to 100 stress scores, 0 meaning no reading.
pub fn decode_stress_day(record: &[u8]) -> Result<DaySeries, Error> {
    day_series(record, &SPO2_LAYOUT)
}

/// Data type 16; item values are milliseconds of an HRV measure the vendor's app labels RMSSD, which no record states.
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
        start_second: u32_at(record, START_TIME_OFFSET)?,
        resting_bpm: byte_at(record, RESTING_HEART_RATE_OFFSET)?,
        zones,
        items: series_items(record, &HEART_RATE_LAYOUT)?,
    })
}

fn day_series(record: &[u8], layout: &SeriesLayout) -> Result<DaySeries, Error> {
    Ok(DaySeries {
        date: date_at(record, DATE_OFFSET)?,
        start_minute: u32_at(record, START_TIME_OFFSET)?,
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

/// Each reading's instant and value; a gap filler moves the clock on but is no reading.
fn timed_readings(
    items: &[SeriesItem],
    mut clock: ItemClock,
) -> Result<Vec<(UnixSeconds, u8)>, InstantOutOfRange> {
    let mut readings = Vec::with_capacity(items.len());
    for item in items {
        let at = clock.next(item.offset_from_previous)?;
        if item.is_reading() {
            readings.push((at, item.value));
        }
    }
    Ok(readings)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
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
                start_minute: 480,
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
                start_minute: 480,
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
                start_second: 480,
                resting_bpm: 58,
                zones: expected_zones,
                items: items(&[(0, 72)]),
            })
        );
    }

    fn reading(at: u32, measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(at),
            end: UnixSeconds(at),
            measurement,
        }
    }

    #[test]
    fn places_spo2_readings_by_minutes_and_skips_a_gap_filler() {
        let day = DaySeries {
            date: date(),
            start_minute: 300,
            items: items(&[(0, 97), (0xFF, 0), (5, 98)]),
        };

        assert_eq!(
            spo2_samples(&day, INDIA),
            Ok(vec![
                reading(1_795_908_600, Measurement::OxygenSaturation { percent: 97 }),
                reading(1_795_924_200, Measurement::OxygenSaturation { percent: 98 }),
            ])
        );
    }

    #[test]
    fn keeps_spo2_readings_from_60_percent() {
        let day = DaySeries {
            date: date(),
            start_minute: 300,
            items: items(&[(0, 97), (5, 59), (5, 60), (5, 0)]),
        };

        assert_eq!(
            spo2_samples(&day, INDIA),
            Ok(vec![
                reading(1_795_908_600, Measurement::OxygenSaturation { percent: 97 }),
                reading(1_795_909_200, Measurement::OxygenSaturation { percent: 60 }),
            ])
        );
    }

    #[test]
    fn places_heart_rates_by_seconds() {
        let day = HeartRateDay {
            date: date(),
            start_second: 32_400,
            resting_bpm: 58,
            zones: Vec::new(),
            items: items(&[(30, 72), (45, 75)]),
        };

        assert_eq!(
            day.samples(INDIA),
            Ok(vec![
                reading(1_795_923_030, Measurement::HeartRate { bpm: 72 }),
                reading(1_795_923_075, Measurement::HeartRate { bpm: 75 }),
                Sample {
                    start: UnixSeconds(1_795_890_600),
                    end: UnixSeconds(1_795_977_000),
                    measurement: Measurement::RestingHeartRate { bpm: 58 }
                },
            ])
        );
    }

    #[test]
    fn skips_a_resting_rate_of_zero() {
        let day = HeartRateDay {
            date: date(),
            start_second: 32_400,
            resting_bpm: 0,
            zones: Vec::new(),
            items: Vec::new(),
        };

        assert_eq!(day.samples(INDIA), Ok(Vec::new()));
    }

    #[test]
    fn places_hrv_readings_by_minutes_and_keeps_only_one_to_two_hundred() {
        let day = DaySeries {
            date: date(),
            start_minute: 540,
            items: items(&[(10, 45), (5, 0), (5, 201), (5, 200), (5, 1)]),
        };
        let hrv = |milliseconds| Measurement::HeartRateVariability { milliseconds };

        assert_eq!(
            hrv_samples(&day, INDIA),
            Ok(vec![
                reading(1_795_923_600, hrv(45)),
                reading(1_795_924_500, hrv(200)),
                reading(1_795_924_800, hrv(1)),
            ])
        );
    }

    #[test]
    fn places_stress_scores_by_minutes_and_keeps_only_one_to_one_hundred() {
        let day = DaySeries {
            date: date(),
            start_minute: 360,
            items: items(&[(0, 35), (15, 0), (15, 101), (15, 100), (0xFF, 0)]),
        };

        assert_eq!(
            stress_samples(&day, INDIA),
            Ok(vec![
                reading(1_795_912_200, Measurement::Stress { score: 35 }),
                reading(1_795_914_900, Measurement::Stress { score: 100 }),
            ])
        );
    }
}
