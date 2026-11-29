//! Health readings shared by every protocol.

use std::fmt;
use std::num::NonZeroU32;

use crate::time::{LocalDateTime, LocalDay, MinuteOfDay, UnixSeconds, UtcOffset};

const SECONDS_PER_MINUTE: u32 = 60;
const MINUTES_PER_DAY: u32 = 24 * 60;
const CALORIES_PER_KILOCALORIE: u32 = 1_000;
const JOULES_PER_KILOCALORIE: u64 = 4_184;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepStage {
    Awake,
    Light,
    Deep,
    Rem,
    Unknown(u8),
}

/// The 0 to 3 coding that Moyoung and ZH both use.
impl From<u8> for SleepStage {
    fn from(code: u8) -> Self {
        match code {
            0 => SleepStage::Awake,
            1 => SleepStage::Light,
            2 => SleepStage::Deep,
            3 => SleepStage::Rem,
            other => SleepStage::Unknown(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateSample {
    pub starts_at: MinuteOfDay,
    pub bpm: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepSample {
    pub starts_at: MinuteOfDay,
    pub steps: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Sample {
    pub starts_at: MinuteOfDay,
    pub percent: u8,
}

/// Skin temperature in tenths of a degree Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkinTemperatureSample {
    pub starts_at: MinuteOfDay,
    pub deci_celsius: u16,
}

/// Blood pressure in mmHg over one slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BloodPressureSample {
    pub starts_at: MinuteOfDay,
    pub systolic_mmhg: u16,
    pub diastolic_mmhg: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measurement {
    StepCount(u32),
    HeartRate {
        bpm: u8,
    },
    Sleep(SleepStage),
    OxygenSaturation {
        percent: u8,
    },
    SkinTemperature {
        deci_celsius: u16,
    },
    BloodPressure {
        systolic_mmhg: u16,
        diastolic_mmhg: u16,
    },
    /// A vendor's stress score; scales differ between vendors.
    Stress {
        score: u8,
    },
    /// Heart-rate variability in milliseconds; vendors rarely say which measure it is.
    HeartRateVariability {
        milliseconds: u16,
    },
    /// Distance walked or run over the sample's interval, in meters.
    Distance {
        meters: u32,
    },
    /// Active energy burned over the sample's interval, in joules.
    ActiveEnergy {
        joules: u32,
    },
    /// Energy burned over the sample's interval, in joules, where the watch does not say
    /// whether it is active or total energy.
    EnergyBurned {
        joules: u32,
    },
    /// Breaths per minute.
    RespiratoryRate {
        breaths_per_minute: u8,
    },
    /// Heart rate at rest, as the vendor works it out over the day.
    RestingHeartRate {
        bpm: u8,
    },
}

/// One reading over `[start, end)` in absolute time, whatever protocol it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub start: UnixSeconds,
    pub end: UnixSeconds,
    pub measurement: Measurement,
}

/// An ECG scale as an exact ratio: `microvolts` per `units` raw units, so 100 µV per 15 units stays exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MicrovoltsPerUnit {
    pub microvolts: u32,
    pub units: NonZeroU32,
}

/// One single-channel ECG recording; sample `i` was taken `i / sample_rate_hz` seconds after `start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcgRecording {
    pub start: UnixSeconds,
    pub sample_rate_hz: u16,
    /// The watch's own units, kept as they arrived.
    pub raw_samples: Vec<i32>,
    /// `None` while the watch's scale is not settled; never a guess.
    pub microvolts_per_unit: Option<MicrovoltsPerUnit>,
}

/// A local time that falls outside the instants `UnixSeconds` can hold (1970 to 2106).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstantOutOfRange;

impl fmt::Display for InstantOutOfRange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "time is outside 1970 to 2106")
    }
}

impl std::error::Error for InstantOutOfRange {}

/// A reading that covers one fixed-length slot starting at a minute of the local day.
pub trait SlotReading {
    fn starts_at(&self) -> MinuteOfDay;
    fn measurement(&self) -> Measurement;
}

impl SlotReading for HeartRateSample {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::HeartRate { bpm: self.bpm }
    }
}

impl SlotReading for StepSample {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::StepCount(u32::from(self.steps))
    }
}

impl SlotReading for Spo2Sample {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::OxygenSaturation {
            percent: self.percent,
        }
    }
}

impl SlotReading for SkinTemperatureSample {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::SkinTemperature {
            deci_celsius: self.deci_celsius,
        }
    }
}

impl SlotReading for BloodPressureSample {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::BloodPressure {
            systolic_mmhg: self.systolic_mmhg,
            diastolic_mmhg: self.diastolic_mmhg,
        }
    }
}

/// A blood pressure from the two bytes a watch sends; a zero in either means no reading.
pub fn blood_pressure_reading(systolic_mmhg: u8, diastolic_mmhg: u8) -> Option<Measurement> {
    (systolic_mmhg != 0 && diastolic_mmhg != 0).then_some(Measurement::BloodPressure {
        systolic_mmhg: u16::from(systolic_mmhg),
        diastolic_mmhg: u16::from(diastolic_mmhg),
    })
}

/// Joules in a count of calories (thousandths of a kilocalorie), halves rounded up.
pub fn joules_from_calories(calories: u32) -> u32 {
    joules_from_kilocalorie_parts(calories, CALORIES_PER_KILOCALORIE)
}

/// Joules in a count of kilocalories.
pub fn joules_from_kilocalories(kilocalories: u32) -> u32 {
    joules_from_kilocalorie_parts(kilocalories, 1)
}

/// Joules in `parts` of a kilocalorie divided into `parts_per_kilocalorie`, halves rounded up.
pub fn joules_from_kilocalorie_parts(parts: u32, parts_per_kilocalorie: u32) -> u32 {
    let joules = rounded_quotient(
        u64::from(parts) * JOULES_PER_KILOCALORIE,
        u64::from(parts_per_kilocalorie),
    );
    u32::try_from(joules).unwrap_or(u32::MAX)
}

/// A reading that spans the whole local day.
pub fn day_long_sample(
    day: LocalDay,
    measurement: Measurement,
) -> Result<Sample, InstantOutOfRange> {
    Ok(Sample {
        start: day.instant(0).ok_or(InstantOutOfRange)?,
        end: day.instant(MINUTES_PER_DAY).ok_or(InstantOutOfRange)?,
        measurement,
    })
}

/// A reading taken at one wall-clock moment, as a zero-length sample.
pub fn instant_sample(
    at: LocalDateTime,
    offset: UtcOffset,
    measurement: Measurement,
) -> Result<Sample, InstantOutOfRange> {
    let instant = at.instant(offset).ok_or(InstantOutOfRange)?;
    Ok(Sample {
        start: instant,
        end: instant,
        measurement,
    })
}

/// `value / divisor` rounded to the nearest whole number, halves up.
pub fn divide_rounding_half_up(value: u32, divisor: u32) -> u32 {
    let rounded = rounded_quotient(u64::from(value), u64::from(divisor));
    u32::try_from(rounded).expect("a quotient never exceeds its dividend")
}

fn rounded_quotient(dividend: u64, divisor: u64) -> u64 {
    (dividend + divisor / 2) / divisor
}

/// Anchors slots of `slot_minutes` on a local day.
pub fn slot_samples<R: SlotReading>(
    day: LocalDay,
    readings: &[R],
    slot_minutes: u16,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    readings
        .iter()
        .map(|reading| {
            slot_sample(
                day,
                reading.starts_at(),
                slot_minutes,
                reading.measurement(),
            )
        })
        .collect()
}

fn slot_sample(
    day: LocalDay,
    starts_at: MinuteOfDay,
    slot_minutes: u16,
    measurement: Measurement,
) -> Result<Sample, InstantOutOfRange> {
    let start = day
        .instant(u32::from(starts_at.0))
        .ok_or(InstantOutOfRange)?;
    let end = start
        .0
        .checked_add(u32::from(slot_minutes) * SECONDS_PER_MINUTE)
        .ok_or(InstantOutOfRange)?;
    Ok(Sample {
        start,
        end: UnixSeconds(end),
        measurement,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, UtcOffset};

    #[test]
    fn reads_a_blood_pressure_pair() {
        assert_eq!(
            blood_pressure_reading(120, 80),
            Some(Measurement::BloodPressure {
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            })
        );
    }

    #[test]
    fn skips_a_blood_pressure_with_a_zero_systolic() {
        assert_eq!(blood_pressure_reading(0, 80), None);
    }

    #[test]
    fn skips_a_blood_pressure_with_a_zero_diastolic() {
        assert_eq!(blood_pressure_reading(120, 0), None);
    }

    #[test]
    fn anchors_a_blood_pressure_slot_on_the_local_day() {
        let readings = [BloodPressureSample {
            starts_at: MinuteOfDay(480),
            systolic_mmhg: 121,
            diastolic_mmhg: 79,
        }];

        assert_eq!(
            slot_samples(NOVEMBER_29_2026_IN_INDIA, &readings, 5)
                .map(|samples| samples[0].measurement),
            Ok(Measurement::BloodPressure {
                systolic_mmhg: 121,
                diastolic_mmhg: 79
            })
        );
    }

    #[test]
    fn rounds_a_half_up() {
        assert_eq!(divide_rounding_half_up(1_500, 1_000), 2);
    }

    #[test]
    fn rounds_below_a_half_down() {
        assert_eq!(divide_rounding_half_up(1_499, 1_000), 1);
    }

    #[test]
    fn divides_the_largest_value_without_overflow() {
        assert_eq!(divide_rounding_half_up(u32::MAX, 1), u32::MAX);
    }

    const NOVEMBER_29_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        offset: UtcOffset { minutes: 330 },
    };

    #[test]
    fn spans_a_whole_local_day() {
        assert_eq!(
            day_long_sample(
                NOVEMBER_29_2026_IN_INDIA,
                Measurement::RestingHeartRate { bpm: 58 }
            ),
            Ok(Sample {
                start: UnixSeconds(1_795_890_600),
                end: UnixSeconds(1_795_977_000),
                measurement: Measurement::RestingHeartRate { bpm: 58 },
            })
        );
    }

    #[test]
    fn anchors_a_heart_rate_slot_on_the_local_day() {
        let readings = [HeartRateSample {
            starts_at: MinuteOfDay(480),
            bpm: 72,
        }];

        assert_eq!(
            slot_samples(NOVEMBER_29_2026_IN_INDIA, &readings, 5),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_700),
                measurement: Measurement::HeartRate { bpm: 72 },
            }])
        );
    }

    #[test]
    fn anchors_a_step_slot_on_the_local_day() {
        let readings = [StepSample {
            starts_at: MinuteOfDay(360),
            steps: 100,
        }];

        assert_eq!(
            slot_samples(NOVEMBER_29_2026_IN_INDIA, &readings, 5),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_912_200),
                end: UnixSeconds(1_795_912_500),
                measurement: Measurement::StepCount(100),
            }])
        );
    }

    #[test]
    fn anchors_spo2_and_skin_temperature_slots_as_their_own_measurements() {
        let spo2 = slot_samples(
            NOVEMBER_29_2026_IN_INDIA,
            &[Spo2Sample {
                starts_at: MinuteOfDay(480),
                percent: 97,
            }],
            5,
        );
        let temperature = slot_samples(
            NOVEMBER_29_2026_IN_INDIA,
            &[SkinTemperatureSample {
                starts_at: MinuteOfDay(480),
                deci_celsius: 342,
            }],
            5,
        );

        assert_eq!(
            (
                spo2.map(|samples| samples[0].measurement),
                temperature.map(|samples| samples[0].measurement)
            ),
            (
                Ok(Measurement::OxygenSaturation { percent: 97 }),
                Ok(Measurement::SkinTemperature { deci_celsius: 342 })
            )
        );
    }

    #[test]
    fn converts_calories_to_joules_rounding_halves_up() {
        let joules = [0, 1, 499, 500, 1_500].map(joules_from_calories);

        assert_eq!(joules, [0, 4, 2_088, 2_092, 6_276]);
    }

    #[test]
    fn converts_kilocalories_to_exact_joules() {
        let joules = [0, 1, 255].map(joules_from_kilocalories);

        assert_eq!(joules, [0, 4_184, 1_066_920]);
    }

    #[test]
    fn rounds_a_half_joule_up_in_ten_thousandths_of_a_kilocalorie() {
        assert_eq!(joules_from_kilocalorie_parts(625, 10_000), 262);
    }

    #[test]
    fn saturates_joules_at_the_largest_count() {
        assert_eq!(joules_from_calories(u32::MAX), u32::MAX);
    }

    #[test]
    fn rejects_a_day_before_1970() {
        let day = LocalDay {
            date: LocalDate {
                year: 1969,
                month: 12,
                day: 31,
            },
            offset: UtcOffset { minutes: 0 },
        };
        let readings = [StepSample {
            starts_at: MinuteOfDay(0),
            steps: 1,
        }];

        assert_eq!(slot_samples(day, &readings, 5), Err(InstantOutOfRange));
    }

    #[test]
    fn maps_every_documented_stage_code() {
        let stages: Vec<SleepStage> = (0..=3).map(SleepStage::from).collect();

        assert_eq!(
            stages,
            vec![
                SleepStage::Awake,
                SleepStage::Light,
                SleepStage::Deep,
                SleepStage::Rem
            ]
        );
    }

    #[test]
    fn keeps_an_undocumented_stage_code() {
        assert_eq!(SleepStage::from(7), SleepStage::Unknown(7));
    }
    #[test]
    fn anchors_an_instant_reading_at_its_wall_clock_time() {
        let at = LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 8,
            minute: 30,
            second: 15,
        };
        let measurement = Measurement::BloodPressure {
            systolic_mmhg: 121,
            diastolic_mmhg: 79,
        };

        assert_eq!(
            instant_sample(at, UtcOffset { minutes: 330 }, measurement),
            Ok(Sample {
                start: UnixSeconds(1_795_921_215),
                end: UnixSeconds(1_795_921_215),
                measurement
            })
        );
    }
}
