use std::ops::RangeInclusive;

use super::Error;
use super::bytes::{array_at, byte_at, date_at, items_at, size_at, u16_at, u32_at};
use super::item_clock::{ItemClock, TimeUnit, reading_at};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDate, LocalDay, MinuteOfDay, UtcOffset};

const DATE_OFFSET: usize = 0;
const START_TIME_OFFSET: usize = 4;

const BLOOD_PRESSURE_DATA_SIZE_OFFSET: usize = 13;
const BLOOD_PRESSURE_HEAD_LENGTH: usize = 27;
const BLOOD_PRESSURE_ITEM_LENGTH: usize = 3;

const RESPIRATION_ITEM_COUNT_OFFSET: usize = 4;
const RESPIRATION_HEAD_LENGTH: usize = 14;
const RESPIRATION_ITEM_LENGTH: usize = 5;

const TEMPERATURE_DATE_OFFSET: usize = 1;
const TEMPERATURE_HOUR_OFFSET: usize = 5;
const TEMPERATURE_MINUTE_OFFSET: usize = 6;
const TEMPERATURE_START_TIME_OFFSET: usize = 8;
const TEMPERATURE_OFFSET_UNIT_OFFSET: usize = 26;
const AVERAGE_TEMPERATURE_OFFSET: usize = 14;
const MAXIMUM_TEMPERATURE_OFFSET: usize = 16;
const MINIMUM_TEMPERATURE_OFFSET: usize = 18;
const TEMPERATURE_HEAD_LENGTH: usize = 32;
const TEMPERATURE_ITEM_LENGTH: usize = 3;
const SECONDS_OFFSET_UNIT: u16 = 0;
const MINUTES_OFFSET_UNIT: u16 = 1;
const SECONDS_PER_MINUTE: u32 = 60;
const NO_TEMPERATURE: u16 = 0;
const BREATHS_PER_MINUTE: RangeInclusive<u8> = 4..=60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BloodPressureItem {
    pub minutes_after_previous: u8,
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
}

/// Wrist estimates; the first item lies its offset after `start_minute` of the local day. Both count minutes by
/// inference only: the vendor sums them and caps a day at 1440 items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BloodPressureDay {
    pub date: LocalDate,
    pub start_minute: u32,
    pub items: Vec<BloodPressureItem>,
}

impl BloodPressureDay {
    /// One instant reading per item.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.date,
            offset,
        };
        let mut clock = ItemClock::starting(day, self.start_minute, TimeUnit::MINUTES)?;
        self.items
            .iter()
            .map(|item| {
                let measurement = Measurement::BloodPressure {
                    systolic_mmhg: u16::from(item.systolic_mmhg),
                    diastolic_mmhg: u16::from(item.diastolic_mmhg),
                };
                Ok(reading_at(
                    clock.next(item.minutes_after_previous)?,
                    measurement,
                ))
            })
            .collect()
    }
}

/// The vendor calls `respiratory_rate` a respiratory rate without stating its unit; breaths per minute is taken from
/// its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RespirationReading {
    pub seconds_after_midnight: u32,
    pub respiratory_rate: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RespirationDay {
    pub date: LocalDate,
    pub readings: Vec<RespirationReading>,
}

/// What an item offset of a temperature record counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemperatureOffsetUnit {
    Seconds,
    Minutes,
}

impl TemperatureOffsetUnit {
    fn from_code(code: u16) -> Result<Self, Error> {
        match code {
            SECONDS_OFFSET_UNIT => Ok(TemperatureOffsetUnit::Seconds),
            MINUTES_OFFSET_UNIT => Ok(TemperatureOffsetUnit::Minutes),
            _ => Err(Error::UnknownTemperatureOffsetUnit { code }),
        }
    }

    fn seconds_in(self, offset: u8) -> u32 {
        match self {
            TemperatureOffsetUnit::Seconds => u32::from(offset),
            TemperatureOffsetUnit::Minutes => u32::from(offset) * SECONDS_PER_MINUTE,
        }
    }
}

/// Temperatures are sent as tenths of a degree Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemperatureItem {
    pub offset_after_previous: u8,
    pub deci_celsius: u16,
}

/// The first item lies its offset after `start_seconds` of the local day of `date`; an item of 0 is padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemperatureRecord {
    pub date: LocalDate,
    pub time_of_day: MinuteOfDay,
    pub start_seconds: u32,
    pub offset_unit: TemperatureOffsetUnit,
    pub average_deci_celsius: i16,
    pub maximum_deci_celsius: i16,
    pub minimum_deci_celsius: i16,
    pub items: Vec<TemperatureItem>,
}

impl TemperatureRecord {
    /// One instant reading per item, skipping the padding items of value 0.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.date,
            offset,
        };
        let mut clock = ItemClock::starting(day, self.start_seconds, TimeUnit::SECONDS)?;
        let mut samples = Vec::new();
        for item in &self.items {
            let at = clock.next_after(self.offset_unit.seconds_in(item.offset_after_previous))?;
            if item.deci_celsius != NO_TEMPERATURE {
                let deci_celsius = item.deci_celsius;
                samples.push(reading_at(
                    at,
                    Measurement::SkinTemperature { deci_celsius },
                ));
            }
        }
        Ok(samples)
    }
}

impl RespirationDay {
    /// One instant reading per item with a plausible rate, at its seconds after local midnight.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        let day = LocalDay {
            date: self.date,
            offset,
        };
        self.readings
            .iter()
            .filter(|reading| BREATHS_PER_MINUTE.contains(&reading.respiratory_rate))
            .map(|reading| {
                let at =
                    ItemClock::starting(day, reading.seconds_after_midnight, TimeUnit::SECONDS)?
                        .next(0)?;
                let measurement = Measurement::RespiratoryRate {
                    breaths_per_minute: reading.respiratory_rate,
                };
                Ok(reading_at(at, measurement))
            })
            .collect()
    }
}

/// Data type 12.
pub fn decode_blood_pressure_day(record: &[u8]) -> Result<BloodPressureDay, Error> {
    let data_size = size_at(record, BLOOD_PRESSURE_DATA_SIZE_OFFSET)?;
    let items =
        items_at::<BLOOD_PRESSURE_ITEM_LENGTH>(record, BLOOD_PRESSURE_HEAD_LENGTH, data_size)?
            .iter()
            .map(
                |&[minutes_after_previous, systolic_mmhg, diastolic_mmhg]| BloodPressureItem {
                    minutes_after_previous,
                    systolic_mmhg,
                    diastolic_mmhg,
                },
            )
            .collect();
    Ok(BloodPressureDay {
        date: date_at(record, DATE_OFFSET)?,
        start_minute: u32_at(record, START_TIME_OFFSET)?,
        items,
    })
}

/// Data type 14.
pub fn decode_respiration_day(record: &[u8]) -> Result<RespirationDay, Error> {
    let item_count = usize::from(u16_at(record, RESPIRATION_ITEM_COUNT_OFFSET)?);
    let readings = items_at::<RESPIRATION_ITEM_LENGTH>(
        record,
        RESPIRATION_HEAD_LENGTH,
        item_count * RESPIRATION_ITEM_LENGTH,
    )?
    .iter()
    .map(
        |&[time_0, time_1, time_2, time_3, respiratory_rate]| RespirationReading {
            seconds_after_midnight: u32::from_le_bytes([time_0, time_1, time_2, time_3]),
            respiratory_rate,
        },
    )
    .collect();
    Ok(RespirationDay {
        date: date_at(record, DATE_OFFSET)?,
        readings,
    })
}

/// Data type 10; every byte after the head is an item, as the vendor library counts them.
pub fn decode_temperature(record: &[u8]) -> Result<TemperatureRecord, Error> {
    let items_length = record.len().saturating_sub(TEMPERATURE_HEAD_LENGTH);
    let items = items_at::<TEMPERATURE_ITEM_LENGTH>(record, TEMPERATURE_HEAD_LENGTH, items_length)?
        .iter()
        .map(
            |&[offset_after_previous, value_low, value_high]| TemperatureItem {
                offset_after_previous,
                deci_celsius: u16::from_le_bytes([value_low, value_high]),
            },
        )
        .collect();
    Ok(TemperatureRecord {
        date: date_at(record, TEMPERATURE_DATE_OFFSET)?,
        time_of_day: MinuteOfDay::at(
            u16::from(byte_at(record, TEMPERATURE_HOUR_OFFSET)?),
            u16::from(byte_at(record, TEMPERATURE_MINUTE_OFFSET)?),
        ),
        start_seconds: u32_at(record, TEMPERATURE_START_TIME_OFFSET)?,
        offset_unit: TemperatureOffsetUnit::from_code(u16_at(
            record,
            TEMPERATURE_OFFSET_UNIT_OFFSET,
        )?)?,
        average_deci_celsius: i16_at(record, AVERAGE_TEMPERATURE_OFFSET)?,
        maximum_deci_celsius: i16_at(record, MAXIMUM_TEMPERATURE_OFFSET)?,
        minimum_deci_celsius: i16_at(record, MINIMUM_TEMPERATURE_OFFSET)?,
        items,
    })
}

fn i16_at(record: &[u8], offset: usize) -> Result<i16, Error> {
    array_at(record, offset).map(i16::from_le_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const NOVEMBER_29_2026: [u8; 4] = [0xEA, 0x07, 0x0B, 0x1D];

    fn date() -> LocalDate {
        LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        }
    }

    fn temperature_head() -> Vec<u8> {
        vec![
            0x01, 0xEA, 0x07, 0x0B, 0x1D, 0x16, 0x1E, 0x00, 0x68, 0x3C, 0x01, 0x00, 0x00, 0x00,
            0x42, 0x0E, 0x7E, 0x0E, 0xFB, 0xFF, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00,
        ]
    }

    #[test]
    fn decodes_a_blood_pressure_day_after_its_27_byte_head() {
        let record = [
            &NOVEMBER_29_2026[..],
            &[0xE0, 0x01, 0x00, 0x00],
            &[0x00; 5],
            &[0x03, 0x00, 0x00, 0x00],
            &[0x00; 10],
            &[0x00, 121, 79],
        ]
        .concat();

        assert_eq!(
            decode_blood_pressure_day(&record),
            Ok(BloodPressureDay {
                date: date(),
                start_minute: 480,
                items: vec![BloodPressureItem {
                    minutes_after_previous: 0,
                    systolic_mmhg: 121,
                    diastolic_mmhg: 79,
                }],
            })
        );
    }

    #[test]
    fn decodes_respiration_readings_by_their_count() {
        let record = [
            &NOVEMBER_29_2026[..],
            &[0x01, 0x00],
            &[0x00; 8],
            &[0x10, 0x0E, 0x00, 0x00, 16],
        ]
        .concat();

        assert_eq!(
            decode_respiration_day(&record),
            Ok(RespirationDay {
                date: date(),
                readings: vec![RespirationReading {
                    seconds_after_midnight: 3600,
                    respiratory_rate: 16,
                }],
            })
        );
    }

    #[test]
    fn decodes_a_temperature_record_with_signed_summaries() {
        let record = [temperature_head(), vec![0x00, 0x47, 0x0E, 0x3C, 0x4C, 0x0E]].concat();

        assert_eq!(
            decode_temperature(&record),
            Ok(TemperatureRecord {
                date: date(),
                time_of_day: MinuteOfDay::at(22, 30),
                start_seconds: 81_000,
                offset_unit: TemperatureOffsetUnit::Seconds,
                average_deci_celsius: 3650,
                maximum_deci_celsius: 3710,
                minimum_deci_celsius: -5,
                items: vec![
                    TemperatureItem {
                        offset_after_previous: 0,
                        deci_celsius: 3655,
                    },
                    TemperatureItem {
                        offset_after_previous: 60,
                        deci_celsius: 3660,
                    },
                ],
            })
        );
    }

    #[test]
    fn reads_minutes_from_the_temperature_offset_unit() {
        let mut head = temperature_head();
        head[26] = 0x01;

        assert_eq!(
            decode_temperature(&head).map(|record| record.offset_unit),
            Ok(TemperatureOffsetUnit::Minutes)
        );
    }

    #[test]
    fn rejects_an_undocumented_temperature_offset_unit() {
        let mut head = temperature_head();
        head[26] = 0x02;

        assert_eq!(
            decode_temperature(&head),
            Err(Error::UnknownTemperatureOffsetUnit { code: 2 })
        );
    }

    #[test]
    fn rejects_temperature_items_cut_short() {
        let record = [temperature_head(), vec![0x00, 0x47]].concat();

        assert_eq!(
            decode_temperature(&record),
            Err(Error::InvalidRecordLength {
                length: 2,
                record_length: 3
            })
        );
    }

    #[test]
    fn rejects_a_temperature_head_cut_short() {
        assert_eq!(
            decode_temperature(&temperature_head()[..20]),
            Err(Error::PayloadTooShort {
                length: 20,
                needed: 32
            })
        );
    }

    #[test]
    fn places_blood_pressures_by_minutes() {
        let day = BloodPressureDay {
            date: date(),
            start_minute: 420,
            items: vec![
                BloodPressureItem {
                    minutes_after_previous: 0,
                    systolic_mmhg: 121,
                    diastolic_mmhg: 79,
                },
                BloodPressureItem {
                    minutes_after_previous: 30,
                    systolic_mmhg: 118,
                    diastolic_mmhg: 76,
                },
            ],
        };
        let reading = |at, systolic_mmhg, diastolic_mmhg| Sample {
            start: UnixSeconds(at),
            end: UnixSeconds(at),
            measurement: Measurement::BloodPressure {
                systolic_mmhg,
                diastolic_mmhg,
            },
        };

        assert_eq!(
            day.samples(UtcOffset { minutes: 330 }),
            Ok(vec![
                reading(1_795_915_800, 121, 79),
                reading(1_795_917_600, 118, 76),
            ])
        );
    }

    fn temperature_record(
        offset_unit: TemperatureOffsetUnit,
        items: &[(u8, u16)],
    ) -> TemperatureRecord {
        TemperatureRecord {
            date: date(),
            time_of_day: MinuteOfDay::at(22, 30),
            start_seconds: 81_000,
            offset_unit,
            average_deci_celsius: 0,
            maximum_deci_celsius: 0,
            minimum_deci_celsius: 0,
            items: items
                .iter()
                .map(|&(offset_after_previous, deci_celsius)| TemperatureItem {
                    offset_after_previous,
                    deci_celsius,
                })
                .collect(),
        }
    }

    fn skin_temperature(at: u32, deci_celsius: u16) -> Sample {
        Sample {
            start: UnixSeconds(at),
            end: UnixSeconds(at),
            measurement: Measurement::SkinTemperature { deci_celsius },
        }
    }

    #[test]
    fn places_temperatures_by_seconds_and_skips_padding() {
        let record = temperature_record(
            TemperatureOffsetUnit::Seconds,
            &[(0, 3655), (60, 3660), (255, 0), (10, 3671)],
        );

        assert_eq!(
            record.samples(UtcOffset { minutes: 330 }),
            Ok(vec![
                skin_temperature(1_795_971_600, 3655),
                skin_temperature(1_795_971_660, 3660),
                skin_temperature(1_795_971_925, 3671),
            ])
        );
    }

    #[test]
    fn places_temperatures_by_minutes_when_the_record_counts_them() {
        let record = temperature_record(
            TemperatureOffsetUnit::Minutes,
            &[(1, 3655), (2, 0), (3, 3671)],
        );

        assert_eq!(
            record.samples(UtcOffset { minutes: 330 }),
            Ok(vec![
                skin_temperature(1_795_971_660, 3655),
                skin_temperature(1_795_971_960, 3671),
            ])
        );
    }

    #[test]
    fn places_respiratory_rates_by_seconds_after_local_midnight() {
        let day = RespirationDay {
            date: date(),
            readings: [(3600, 16), (7200, 4), (43_200, 60)]
                .map(
                    |(seconds_after_midnight, respiratory_rate)| RespirationReading {
                        seconds_after_midnight,
                        respiratory_rate,
                    },
                )
                .to_vec(),
        };
        let reading = |at, breaths_per_minute| Sample {
            start: UnixSeconds(at),
            end: UnixSeconds(at),
            measurement: Measurement::RespiratoryRate { breaths_per_minute },
        };

        assert_eq!(
            day.samples(UtcOffset { minutes: 330 }),
            Ok(vec![
                reading(1_795_894_200, 16),
                reading(1_795_897_800, 4),
                reading(1_795_933_800, 60),
            ])
        );
    }

    #[test]
    fn skips_respiratory_rates_outside_4_to_60() {
        let day = RespirationDay {
            date: date(),
            readings: [0, 3, 61, 255]
                .map(|respiratory_rate| RespirationReading {
                    seconds_after_midnight: 3600,
                    respiratory_rate,
                })
                .to_vec(),
        };

        assert_eq!(day.samples(UtcOffset { minutes: 330 }), Ok(Vec::new()));
    }
}
