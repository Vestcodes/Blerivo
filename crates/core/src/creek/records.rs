use super::Error;
use crate::time::{LocalDate, LocalDateTime, MinuteOfDay};

const HEART_RATE_HEAD_LENGTH: usize = 30;
const HEART_RATE_ZONES: usize = 5;
const ZONE_LENGTH: usize = 3;
const ZONES_OFFSET: usize = 9;
const SPO2_HEAD_LENGTH: usize = 14;
const ACTIVITY_HEAD_LENGTH: usize = 55;
const STAND_HOURS: usize = 24;
const STAND_OFFSET: usize = 26;
const SERIES_HEAD_LENGTH: usize = 12;
const HRV_HEAD_LENGTH: usize = 14;
const BODY_TEMPERATURE_HEAD_LENGTH: usize = 17;
const TEMPERATURE_OFFSET: usize = 3;
const SLEEP_HEAD_LENGTH: usize = 29;
const SLEEP_TIME_LENGTH: usize = 7;
const WITH_PULSE_ITEM_VERSION: u8 = 2;

/// A day head's date and start time; the start time's unit and epoch are not documented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayHead {
    pub date: LocalDate,
    pub start_time: u32,
}

/// One of five heart-rate zones: its lower bound and the minutes counted in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateZone {
    pub threshold_bpm: u8,
    pub minutes: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateHead {
    pub day: DayHead,
    /// The one resting rate the watch works out for the day; 0 is read as none.
    pub resting_bpm: u8,
    pub zones: [HeartRateZone; HEART_RATE_ZONES],
    pub data_size: u32,
    pub average_bpm: u8,
    pub raised_bpm: u8,
}

/// A value at an offset from the day head's start time; the offset's unit is not documented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffsetValue {
    pub offset: u8,
    pub value: u8,
}

/// `kind` has no documented meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LowHeartRate {
    pub at: MinuteOfDay,
    pub kind: u8,
    pub bpm: u8,
}

/// `item_version` picks the item form of the records that follow, see `item_form`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Head {
    pub day: DayHead,
    pub data_size: u32,
    pub average_percent: u8,
    pub item_version: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spo2ItemForm {
    /// Offset, saturation and pulse rate.
    WithPulse,
    /// Offset and saturation; also the form of records with no head before them.
    Plain,
}

impl Spo2Head {
    pub fn item_form(&self) -> Spo2ItemForm {
        if self.item_version == WITH_PULSE_ITEM_VERSION {
            Spo2ItemForm::WithPulse
        } else {
            Spo2ItemForm::Plain
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2PulseItem {
    pub offset: u8,
    pub percent: u8,
    pub pulse_bpm: u8,
}

/// Daily totals; the calories are kcal and the distance is metres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityHead {
    pub date: LocalDate,
    pub start_time: u16,
    pub steps: u32,
    pub exercise_minutes: u32,
    pub activity_kilocalories: u32,
    pub rest_calories: u32,
    pub distance_meters: u32,
    pub stand_time: [u8; STAND_HOURS],
    pub item_count: u16,
    pub item_interval_support: u8,
    pub item_interval_minutes: u16,
}

/// One interval's values; the calories are kcal and the distance is metres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityItem {
    pub steps: u16,
    pub exercise_minutes: u8,
    pub activity_kilocalories: u8,
    pub rest_calories: u8,
    pub distance_meters: u16,
    pub stand_time: u8,
    pub wear_time: u8,
}

/// The head of stress and respiratory-rate days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesHead {
    pub day: DayHead,
    pub data_size: u32,
}

/// Only the average is documented in milliseconds; whether HRV is RMSSD or SDNN is not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HrvHead {
    pub day: DayHead,
    pub average_ms: u8,
    pub sleep_maximum: u8,
    pub sleep_minimum: u8,
    pub baseline_support: u8,
    pub baseline_maximum: u8,
    pub baseline_minimum: u8,
}

/// One body temperature item in hundredths of a degree Celsius, which the watch sends as a signed 16-bit value;
/// the two thermistor bytes are not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyTemperatureItem {
    pub offset: u8,
    pub centi_celsius: i16,
}

/// The night's summary; the fall-asleep and get-up times are the watch's wall clock, with no zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepHead {
    pub fall_asleep_time: LocalDateTime,
    pub get_up_time: LocalDateTime,
    pub total_minutes: u16,
    pub wake_minutes: u16,
    pub light_minutes: u16,
    pub deep_minutes: u16,
    pub rem_minutes: u16,
    pub wake_count: u8,
    pub light_count: u8,
    pub deep_count: u8,
    pub rem_count: u8,
    pub score: u8,
}

/// Stage 1 awake, 2 light, 3 deep, 4 REM; the duration is in minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepItem {
    pub stage: u8,
    pub duration: u8,
}

pub fn decode_heart_rate_head(data: &[u8]) -> Result<HeartRateHead, Error> {
    require_length(data, HEART_RATE_HEAD_LENGTH)?;
    let zone = |index: usize| {
        let at = ZONES_OFFSET + index * ZONE_LENGTH;
        HeartRateZone {
            threshold_bpm: data[at],
            minutes: u16_le(data, at + 1),
        }
    };
    Ok(HeartRateHead {
        day: day_head(data),
        resting_bpm: data[8],
        zones: std::array::from_fn(zone),
        data_size: u32_le(data, 24),
        average_bpm: data[28],
        raised_bpm: data[29],
    })
}

/// Two-byte items of heart rate, stress, HRV, respiratory rate and the short SpO2 form.
pub fn decode_offset_values(data: &[u8]) -> Result<Vec<OffsetValue>, Error> {
    Ok(fixed_items::<2>(data)?
        .iter()
        .map(|[offset, value]| OffsetValue {
            offset: *offset,
            value: *value,
        })
        .collect())
}

pub fn decode_low_heart_rates(data: &[u8]) -> Result<Vec<LowHeartRate>, Error> {
    Ok(fixed_items::<4>(data)?
        .iter()
        .map(|[hour, minute, kind, bpm]| LowHeartRate {
            at: MinuteOfDay::at(u16::from(*hour), u16::from(*minute)),
            kind: *kind,
            bpm: *bpm,
        })
        .collect())
}

pub fn decode_spo2_head(data: &[u8]) -> Result<Spo2Head, Error> {
    require_length(data, SPO2_HEAD_LENGTH)?;
    Ok(Spo2Head {
        day: day_head(data),
        data_size: u32_le(data, 8),
        average_percent: data[12],
        item_version: data[13],
    })
}

pub fn decode_spo2_pulse_items(data: &[u8]) -> Result<Vec<Spo2PulseItem>, Error> {
    Ok(fixed_items::<3>(data)?
        .iter()
        .map(|[offset, percent, pulse_bpm]| Spo2PulseItem {
            offset: *offset,
            percent: *percent,
            pulse_bpm: *pulse_bpm,
        })
        .collect())
}

pub fn decode_activity_head(data: &[u8]) -> Result<ActivityHead, Error> {
    require_length(data, ACTIVITY_HEAD_LENGTH)?;
    Ok(ActivityHead {
        date: date(data),
        start_time: u16_le(data, 4),
        steps: u32_le(data, 6),
        exercise_minutes: u32_le(data, 10),
        activity_kilocalories: u32_le(data, 14),
        rest_calories: u32_le(data, 18),
        distance_meters: u32_le(data, 22),
        stand_time: data[STAND_OFFSET..STAND_OFFSET + STAND_HOURS]
            .try_into()
            .expect("the length check covers the stand hours"),
        item_count: u16_le(data, 50),
        item_interval_support: data[52],
        item_interval_minutes: u16_le(data, 53),
    })
}

pub fn decode_activity_items(data: &[u8]) -> Result<Vec<ActivityItem>, Error> {
    Ok(fixed_items::<9>(data)?
        .iter()
        .map(|item| ActivityItem {
            steps: u16_le(item, 0),
            exercise_minutes: item[2],
            activity_kilocalories: item[3],
            rest_calories: item[4],
            distance_meters: u16_le(item, 5),
            stand_time: item[7],
            wear_time: item[8],
        })
        .collect())
}

pub fn decode_series_head(data: &[u8]) -> Result<SeriesHead, Error> {
    require_length(data, SERIES_HEAD_LENGTH)?;
    Ok(SeriesHead {
        day: day_head(data),
        data_size: u32_le(data, 8),
    })
}

pub fn decode_hrv_head(data: &[u8]) -> Result<HrvHead, Error> {
    require_length(data, HRV_HEAD_LENGTH)?;
    Ok(HrvHead {
        day: day_head(data),
        average_ms: data[8],
        sleep_maximum: data[9],
        sleep_minimum: data[10],
        baseline_support: data[11],
        baseline_maximum: data[12],
        baseline_minimum: data[13],
    })
}

/// Only the day is read; the baselines and the sleep average are not emitted.
pub fn decode_body_temperature_head(data: &[u8]) -> Result<DayHead, Error> {
    require_length(data, BODY_TEMPERATURE_HEAD_LENGTH)?;
    Ok(day_head(data))
}

pub fn decode_body_temperature_items(data: &[u8]) -> Result<Vec<BodyTemperatureItem>, Error> {
    Ok(fixed_items::<5>(data)?
        .iter()
        .map(|item| BodyTemperatureItem {
            offset: item[0],
            centi_celsius: i16::from_le_bytes([
                item[TEMPERATURE_OFFSET],
                item[TEMPERATURE_OFFSET + 1],
            ]),
        })
        .collect())
}

pub fn decode_sleep_head(data: &[u8]) -> Result<SleepHead, Error> {
    require_length(data, SLEEP_HEAD_LENGTH)?;
    Ok(SleepHead {
        fall_asleep_time: sleep_time(data, 0),
        get_up_time: sleep_time(data, SLEEP_TIME_LENGTH),
        total_minutes: u16_le(data, 14),
        wake_minutes: u16_le(data, 16),
        light_minutes: u16_le(data, 18),
        deep_minutes: u16_le(data, 20),
        rem_minutes: u16_le(data, 22),
        wake_count: data[24],
        light_count: data[25],
        deep_count: data[26],
        rem_count: data[27],
        score: data[28],
    })
}

pub fn decode_sleep_items(data: &[u8]) -> Result<Vec<SleepItem>, Error> {
    Ok(fixed_items::<2>(data)?
        .iter()
        .map(|[stage, duration]| SleepItem {
            stage: *stage,
            duration: *duration,
        })
        .collect())
}

/// Year as u16 little-endian, then month, day, hour, minute and second.
fn sleep_time(data: &[u8], offset: usize) -> LocalDateTime {
    LocalDateTime {
        year: u16_le(data, offset),
        month: data[offset + 2],
        day: data[offset + 3],
        hour: data[offset + 4],
        minute: data[offset + 5],
        second: data[offset + 6],
    }
}

fn day_head(data: &[u8]) -> DayHead {
    DayHead {
        date: date(data),
        start_time: u32_le(data, 4),
    }
}

fn date(data: &[u8]) -> LocalDate {
    LocalDate {
        year: u16_le(data, 0),
        month: data[2],
        day: data[3],
    }
}

fn fixed_items<const LENGTH: usize>(data: &[u8]) -> Result<&[[u8; LENGTH]], Error> {
    if !data.len().is_multiple_of(LENGTH) {
        return Err(Error::InvalidItemLength {
            length: data.len(),
            item_length: LENGTH,
        });
    }
    Ok(data.as_chunks::<LENGTH>().0)
}

fn require_length(data: &[u8], minimum: usize) -> Result<(), Error> {
    if data.len() < minimum {
        return Err(Error::RecordTooShort {
            length: data.len(),
            minimum,
        });
    }
    Ok(())
}

fn u16_le(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn u32_le(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };
    const DAY: DayHead = DayHead {
        date: NOVEMBER_29_2026,
        start_time: 1_440,
    };

    #[test]
    fn decodes_a_heart_rate_day_head_with_its_zones() {
        let data = [
            0xEA, 0x07, 0x0B, 0x1D, 0xA0, 0x05, 0x00, 0x00, 0x3A, 0x64, 0x1E, 0x00, 0x78, 0x14,
            0x00, 0x8C, 0x0A, 0x00, 0xA0, 0x05, 0x00, 0xB4, 0x00, 0x00, 0x20, 0x01, 0x00, 0x00,
            0x47, 0x5F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];

        assert_eq!(
            decode_heart_rate_head(&data),
            Ok(HeartRateHead {
                day: DAY,
                resting_bpm: 58,
                zones: [
                    HeartRateZone {
                        threshold_bpm: 100,
                        minutes: 30
                    },
                    HeartRateZone {
                        threshold_bpm: 120,
                        minutes: 20
                    },
                    HeartRateZone {
                        threshold_bpm: 140,
                        minutes: 10
                    },
                    HeartRateZone {
                        threshold_bpm: 160,
                        minutes: 5
                    },
                    HeartRateZone {
                        threshold_bpm: 180,
                        minutes: 0
                    },
                ],
                data_size: 288,
                average_bpm: 71,
                raised_bpm: 95
            })
        );
    }

    #[test]
    fn rejects_a_heart_rate_head_cut_before_its_raised_rate() {
        assert_eq!(
            decode_heart_rate_head(&[0; 29]),
            Err(Error::RecordTooShort {
                length: 29,
                minimum: 30
            })
        );
    }

    #[test]
    fn decodes_two_byte_offset_items() {
        assert_eq!(
            decode_offset_values(&[0x00, 0x48, 0x05, 0x4B]),
            Ok(vec![
                OffsetValue {
                    offset: 0,
                    value: 72
                },
                OffsetValue {
                    offset: 5,
                    value: 75
                },
            ])
        );
    }

    #[test]
    fn rejects_items_that_split_an_item() {
        assert_eq!(
            decode_offset_values(&[0x00, 0x48, 0x05]),
            Err(Error::InvalidItemLength {
                length: 3,
                item_length: 2
            })
        );
    }

    #[test]
    fn decodes_low_heart_rates_at_their_clock_time() {
        assert_eq!(
            decode_low_heart_rates(&[0x03, 0x0F, 0x01, 0x30]),
            Ok(vec![LowHeartRate {
                at: MinuteOfDay(195),
                kind: 1,
                bpm: 48
            }])
        );
    }

    #[test]
    fn decodes_the_spo2_day_head() {
        let data = [
            0xEA, 0x07, 0x0B, 0x1D, 0xA0, 0x05, 0x00, 0x00, 0x60, 0x00, 0x00, 0x00, 0x61, 0x02,
        ];

        assert_eq!(
            decode_spo2_head(&data),
            Ok(Spo2Head {
                day: DAY,
                data_size: 96,
                average_percent: 97,
                item_version: 2
            })
        );
    }

    #[test]
    fn rejects_a_cut_spo2_head() {
        assert_eq!(
            decode_spo2_head(&[0; 13]),
            Err(Error::RecordTooShort {
                length: 13,
                minimum: 14
            })
        );
    }

    #[test]
    fn reads_item_version_2_as_items_with_pulse_rate() {
        let head = Spo2Head {
            day: DAY,
            data_size: 0,
            average_percent: 97,
            item_version: 2,
        };

        assert_eq!(head.item_form(), Spo2ItemForm::WithPulse);
    }

    #[test]
    fn reads_any_other_item_version_as_plain_items() {
        let head = Spo2Head {
            day: DAY,
            data_size: 0,
            average_percent: 97,
            item_version: 1,
        };

        assert_eq!(head.item_form(), Spo2ItemForm::Plain);
    }

    #[test]
    fn decodes_spo2_items_with_pulse_rate() {
        assert_eq!(
            decode_spo2_pulse_items(&[0x02, 0x61, 0x44]),
            Ok(vec![Spo2PulseItem {
                offset: 2,
                percent: 97,
                pulse_bpm: 68
            }])
        );
    }

    #[test]
    fn decodes_the_activity_day_totals() {
        let mut data = vec![
            0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x40, 0x1F, 0x00, 0x00, 0x23, 0x00, 0x00, 0x00,
            0x40, 0x01, 0x00, 0x00, 0xDC, 0x05, 0x00, 0x00, 0x70, 0x17, 0x00, 0x00,
        ];
        data.extend(0..24);
        data.extend([0x60, 0x00, 0x01, 0x0F, 0x00]);

        assert_eq!(
            decode_activity_head(&data),
            Ok(ActivityHead {
                date: NOVEMBER_29_2026,
                start_time: 0,
                steps: 8_000,
                exercise_minutes: 35,
                activity_kilocalories: 320,
                rest_calories: 1_500,
                distance_meters: 6_000,
                stand_time: std::array::from_fn(|hour| hour as u8),
                item_count: 96,
                item_interval_support: 1,
                item_interval_minutes: 15
            })
        );
    }

    #[test]
    fn rejects_activity_totals_cut_before_the_item_interval() {
        assert_eq!(
            decode_activity_head(&[0; 54]),
            Err(Error::RecordTooShort {
                length: 54,
                minimum: 55
            })
        );
    }

    #[test]
    fn decodes_nine_byte_activity_items() {
        assert_eq!(
            decode_activity_items(&[0x78, 0x00, 0x02, 0x0F, 0x0A, 0x5A, 0x00, 0x01, 0x0F]),
            Ok(vec![ActivityItem {
                steps: 120,
                exercise_minutes: 2,
                activity_kilocalories: 15,
                rest_calories: 10,
                distance_meters: 90,
                stand_time: 1,
                wear_time: 15
            }])
        );
    }

    #[test]
    fn decodes_a_stress_or_respiratory_day_head() {
        let data = [
            0xEA, 0x07, 0x0B, 0x1D, 0xA0, 0x05, 0x00, 0x00, 0x30, 0x00, 0x00, 0x00,
        ];

        assert_eq!(
            decode_series_head(&data),
            Ok(SeriesHead {
                day: DAY,
                data_size: 48
            })
        );
    }

    #[test]
    fn rejects_a_cut_series_head() {
        assert_eq!(
            decode_series_head(&[0; 11]),
            Err(Error::RecordTooShort {
                length: 11,
                minimum: 12
            })
        );
    }

    #[test]
    fn decodes_the_hrv_day_head() {
        let data = [
            0xEA, 0x07, 0x0B, 0x1D, 0xA0, 0x05, 0x00, 0x00, 0x2A, 0x3C, 0x1E, 0x01, 0x37, 0x23,
        ];

        assert_eq!(
            decode_hrv_head(&data),
            Ok(HrvHead {
                day: DAY,
                average_ms: 42,
                sleep_maximum: 60,
                sleep_minimum: 30,
                baseline_support: 1,
                baseline_maximum: 55,
                baseline_minimum: 35
            })
        );
    }

    #[test]
    fn decodes_the_day_of_a_body_temperature_head() {
        let mut data = vec![0xEA, 0x07, 0x0B, 0x1D, 0xA0, 0x05, 0x00, 0x00];
        data.resize(17, 0);

        assert_eq!(decode_body_temperature_head(&data), Ok(DAY));
    }

    #[test]
    fn rejects_a_cut_body_temperature_head() {
        assert_eq!(
            decode_body_temperature_head(&[0; 16]),
            Err(Error::RecordTooShort {
                length: 16,
                minimum: 17
            })
        );
    }

    #[test]
    fn decodes_five_byte_body_temperature_items_with_a_signed_temperature() {
        let data = [
            0x1E, 0x10, 0x11, 0x54, 0x0D, //
            0x0A, 0x10, 0x11, 0x88, 0xFF,
        ];

        assert_eq!(
            decode_body_temperature_items(&data),
            Ok(vec![
                BodyTemperatureItem {
                    offset: 30,
                    centi_celsius: 3_412
                },
                BodyTemperatureItem {
                    offset: 10,
                    centi_celsius: -120
                }
            ])
        );
    }

    #[test]
    fn rejects_body_temperature_items_that_are_no_multiple_of_five() {
        assert_eq!(
            decode_body_temperature_items(&[0; 7]),
            Err(Error::InvalidItemLength {
                length: 7,
                item_length: 5
            })
        );
    }

    #[test]
    fn rejects_a_cut_hrv_head() {
        assert_eq!(
            decode_hrv_head(&[0; 13]),
            Err(Error::RecordTooShort {
                length: 13,
                minimum: 14
            })
        );
    }

    #[test]
    fn decodes_the_sleep_summary() {
        let data = [
            0xEA, 0x07, 0x0B, 0x1C, 0x17, 0x0A, 0x1E, 0xEA, 0x07, 0x0B, 0x1D, 0x06, 0x0F, 0x00,
            0xA4, 0x01, 0x19, 0x00, 0xF0, 0x00, 0x5F, 0x00, 0x3C, 0x00, 0x03, 0x0C, 0x05, 0x04,
            0x52,
        ];

        assert_eq!(
            decode_sleep_head(&data),
            Ok(SleepHead {
                fall_asleep_time: LocalDateTime {
                    year: 2026,
                    month: 11,
                    day: 28,
                    hour: 23,
                    minute: 10,
                    second: 30
                },
                get_up_time: LocalDateTime {
                    year: 2026,
                    month: 11,
                    day: 29,
                    hour: 6,
                    minute: 15,
                    second: 0
                },
                total_minutes: 420,
                wake_minutes: 25,
                light_minutes: 240,
                deep_minutes: 95,
                rem_minutes: 60,
                wake_count: 3,
                light_count: 12,
                deep_count: 5,
                rem_count: 4,
                score: 82
            })
        );
    }

    #[test]
    fn rejects_a_sleep_summary_cut_before_its_score() {
        assert_eq!(
            decode_sleep_head(&[0; 28]),
            Err(Error::RecordTooShort {
                length: 28,
                minimum: 29
            })
        );
    }

    #[test]
    fn decodes_sleep_items() {
        assert_eq!(
            decode_sleep_items(&[0x02, 0x1E]),
            Ok(vec![SleepItem {
                stage: 2,
                duration: 30
            }])
        );
    }
}
