use super::large_data::EVERY_STORED_DAY;
use super::live::TEMPERATURE_BASE_DECI_CELSIUS;
use super::{Error, encode_large_data_frame};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, SkinTemperatureSample, SlotReading, slot_samples,
};
use crate::time::{LocalDay, MinuteOfDay};

const GET_SPO2_HISTORY: u8 = 0x2A;
const GET_TEMPERATURE_SERIES: u8 = 0x25;
const SPO2_RECORD_LENGTH: usize = 49;
const SPO2_PAIR_LENGTH: usize = 2;
const SERIES_HEADER_LENGTH: usize = 2;
const MINUTES_PER_HOUR: u16 = 60;
const MINUTES_PER_DAY: u16 = 1_440;
const NO_READING: u8 = 0;
const TODAY: u8 = 0;

/// One hour's SpO2 range; the vendor app shows the maximum as the hour's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HourlySpo2 {
    pub starts_at: MinuteOfDay,
    pub max_percent: u8,
    pub min_percent: u8,
}

impl SlotReading for HourlySpo2 {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::OxygenSaturation {
            percent: self.max_percent,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spo2Day {
    pub day_offset: u8,
    pub hours: Vec<HourlySpo2>,
}

impl Spo2Day {
    /// Anchors each hour on `day`, today minus `day_offset`, with its maximum as the value.
    pub fn samples(&self, day: LocalDay) -> Result<Vec<Sample>, InstantOutOfRange> {
        slot_samples(day, &self.hours, MINUTES_PER_HOUR)
    }
}

/// The ring's temperature, which the vendor calls body temperature, every `slot_minutes` from midnight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemperatureDay {
    pub day_offset: u8,
    pub slot_minutes: u8,
    pub readings: Vec<SkinTemperatureSample>,
}

impl TemperatureDay {
    /// The ring sends one day per frame, and today's ends the transfer.
    pub fn is_last(&self) -> bool {
        self.day_offset == TODAY
    }

    /// Anchors each slot on `day`, today minus `day_offset`.
    pub fn samples(&self, day: LocalDay) -> Result<Vec<Sample>, InstantOutOfRange> {
        slot_samples(day, &self.readings, u16::from(self.slot_minutes))
    }
}

pub fn spo2_history_request() -> Vec<u8> {
    encode_large_data_frame(GET_SPO2_HISTORY, &[EVERY_STORED_DAY])
        .expect("a one-byte payload always fits a frame")
}

/// 49-byte records: day offset, then 24 hourly (max, min) pairs; a zero maximum is no reading.
pub fn decode_spo2_history(payload: &[u8]) -> Result<Vec<Spo2Day>, Error> {
    if !payload.len().is_multiple_of(SPO2_RECORD_LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: SPO2_RECORD_LENGTH,
        });
    }
    let (records, _) = payload.as_chunks::<SPO2_RECORD_LENGTH>();
    Ok(records.iter().map(spo2_day).collect())
}

fn spo2_day(record: &[u8; SPO2_RECORD_LENGTH]) -> Spo2Day {
    let [day_offset, hours @ ..] = record;
    let (pairs, _) = hours.as_chunks::<SPO2_PAIR_LENGTH>();
    Spo2Day {
        day_offset: *day_offset,
        hours: pairs
            .iter()
            .zip((0..).step_by(usize::from(MINUTES_PER_HOUR)))
            .filter(|([max_percent, _], _)| *max_percent != NO_READING)
            .map(|(&[max_percent, min_percent], minute)| HourlySpo2 {
                starts_at: MinuteOfDay(minute),
                max_percent,
                min_percent,
            })
            .collect(),
    }
}

/// Every day from `oldest_day_offset` days back to today; the vendor app asks for at most 7.
pub fn temperature_series_request(oldest_day_offset: u8) -> Vec<u8> {
    encode_large_data_frame(GET_TEMPERATURE_SERIES, &[oldest_day_offset])
        .expect("a one-byte payload always fits a frame")
}

/// Day offset, minutes per slot, then one byte per slot of raw / 10 + 20 °C; raw 0 is dropped, as the app does.
pub fn decode_temperature_series(payload: &[u8]) -> Result<TemperatureDay, Error> {
    let [day_offset, slot_minutes, values @ ..] = payload else {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum: SERIES_HEADER_LENGTH,
        });
    };
    if *slot_minutes == 0 {
        // A zero-minute slot gives no reading a time; the vendor app keeps one undated value.
        return Ok(TemperatureDay {
            day_offset: *day_offset,
            slot_minutes: 0,
            readings: Vec::new(),
        });
    }
    let slots_per_day = usize::from(MINUTES_PER_DAY / u16::from(*slot_minutes));
    let readings = values
        .iter()
        .take(slots_per_day)
        .zip((0..).step_by(usize::from(*slot_minutes)))
        .filter(|(raw, _)| **raw != NO_READING)
        .map(|(&raw, minute)| SkinTemperatureSample {
            starts_at: MinuteOfDay(minute),
            deci_celsius: u16::from(raw) + TEMPERATURE_BASE_DECI_CELSIUS,
        })
        .collect();
    Ok(TemperatureDay {
        day_offset: *day_offset,
        slot_minutes: *slot_minutes,
        readings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, UnixSeconds, UtcOffset};

    const NOVEMBER_29_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        offset: UtcOffset { minutes: 330 },
    };

    #[test]
    fn builds_the_documented_spo2_request() {
        assert_eq!(
            spo2_history_request(),
            vec![0xBC, 0x2A, 0x01, 0x00, 0xFF, 0x00, 0xFF]
        );
    }

    #[test]
    fn reads_hourly_ranges_and_skips_hours_without_a_maximum() {
        let mut record = [0; SPO2_RECORD_LENGTH];
        record[..5].copy_from_slice(&[1, 98, 94, 0, 90]);
        record[47..].copy_from_slice(&[97, 92]);

        assert_eq!(
            decode_spo2_history(&record),
            Ok(vec![Spo2Day {
                day_offset: 1,
                hours: vec![
                    HourlySpo2 {
                        starts_at: MinuteOfDay(0),
                        max_percent: 98,
                        min_percent: 94
                    },
                    HourlySpo2 {
                        starts_at: MinuteOfDay(1_380),
                        max_percent: 97,
                        min_percent: 92
                    },
                ]
            }])
        );
    }

    #[test]
    fn rejects_spo2_bytes_that_split_a_record() {
        assert_eq!(
            decode_spo2_history(&[0; 50]),
            Err(Error::InvalidRecordLength {
                length: 50,
                record_length: 49
            })
        );
    }

    #[test]
    fn builds_the_documented_seven_day_temperature_request() {
        assert_eq!(
            temperature_series_request(7),
            vec![0xBC, 0x25, 0x01, 0x00, 0xFE, 0x82, 0x07]
        );
    }

    #[test]
    fn reads_temperatures_per_slot_and_drops_raw_zero() {
        assert_eq!(
            decode_temperature_series(&[2, 30, 0, 154, 160]),
            Ok(TemperatureDay {
                day_offset: 2,
                slot_minutes: 30,
                readings: vec![
                    SkinTemperatureSample {
                        starts_at: MinuteOfDay(30),
                        deci_celsius: 354
                    },
                    SkinTemperatureSample {
                        starts_at: MinuteOfDay(60),
                        deci_celsius: 360
                    },
                ]
            })
        );
    }

    #[test]
    fn keeps_only_the_slots_of_one_day() {
        let day = decode_temperature_series(&[0, 240, 150, 150, 150, 150, 150, 150, 150]);

        assert_eq!(day.map(|day| day.readings.len()), Ok(6));
    }

    #[test]
    fn reads_no_temperature_from_a_zero_minute_slot() {
        assert_eq!(
            decode_temperature_series(&[0, 0, 150]).map(|day| day.readings),
            Ok(Vec::new())
        );
    }

    #[test]
    fn rejects_a_series_without_its_slot_length() {
        assert_eq!(
            decode_temperature_series(&[0]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn ends_the_transfer_with_todays_series() {
        let today = decode_temperature_series(&[0, 30]).unwrap();

        assert!(today.is_last());
    }

    #[test]
    fn anchors_an_hour_with_its_maximum_as_the_value() {
        let day = Spo2Day {
            day_offset: 0,
            hours: vec![HourlySpo2 {
                starts_at: MinuteOfDay(1_380),
                max_percent: 97,
                min_percent: 92,
            }],
        };

        assert_eq!(
            day.samples(NOVEMBER_29_2026_IN_INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_973_400),
                end: UnixSeconds(1_795_977_000),
                measurement: Measurement::OxygenSaturation { percent: 97 },
            }])
        );
    }

    #[test]
    fn anchors_temperature_slots_of_the_series_length() {
        let day = TemperatureDay {
            day_offset: 0,
            slot_minutes: 30,
            readings: vec![SkinTemperatureSample {
                starts_at: MinuteOfDay(30),
                deci_celsius: 354,
            }],
        };

        assert_eq!(
            day.samples(NOVEMBER_29_2026_IN_INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_892_400),
                end: UnixSeconds(1_795_894_200),
                measurement: Measurement::SkinTemperature { deci_celsius: 354 },
            }])
        );
    }
}
