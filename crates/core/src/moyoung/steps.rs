use super::Error;
use super::fields::{require_length, u24_le};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, day_long_sample, joules_from_kilocalories,
};
use crate::time::LocalDay;

const TOTALS_LENGTH: usize = 9;
const TOTALS_WITH_ACTIVE_TIME_LENGTH: usize = 12;
const PACKED_FIELD_LENGTH: usize = 3;
const SLOT_FIELD_LENGTH: usize = 4;
const SLOTTED_TOTALS_LENGTH: usize = 12;
const SLOTTED_TOTALS_WITH_ACTIVE_TIME_LENGTH: usize = 16;
const ACTIVE_TIME_FIELD: usize = 3;
const UNSET_FIELD: u32 = 0x00FF_FFFF;

/// A day's totals; active time comes only in the longer forms, and its unit is not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityTotals {
    pub steps: u32,
    pub distance_metres: u32,
    pub calories_kcal: u32,
    pub active_time: Option<u32>,
}

/// Today's totals from FEE1; the 0x33 day history repeats this layout after its day byte.
pub fn decode_today_activity(value: &[u8]) -> Result<ActivityTotals, Error> {
    if value.len() != TOTALS_LENGTH && value.len() != TOTALS_WITH_ACTIVE_TIME_LENGTH {
        return Err(Error::InvalidActivityLength {
            length: value.len(),
        });
    }
    Ok(ActivityTotals {
        steps: packed_total(value, 0),
        distance_metres: packed_total(value, 1),
        calories_kcal: packed_total(value, 2),
        active_time: (value.len() == TOTALS_WITH_ACTIVE_TIME_LENGTH)
            .then(|| packed_total(value, ACTIVE_TIME_FIELD)),
    })
}

impl ActivityTotals {
    /// The day's distance and active energy, each over the whole local day.
    pub fn day_samples(&self, day: LocalDay) -> Result<Vec<Sample>, InstantOutOfRange> {
        let distance = self.distance_sample(day)?;
        let energy = self.energy_sample(day)?;
        Ok(distance.into_iter().chain(energy).collect())
    }

    /// 0 is also what an unset total reads as, so it has no sample.
    fn distance_sample(&self, day: LocalDay) -> Result<Option<Sample>, InstantOutOfRange> {
        if self.distance_metres == 0 {
            return Ok(None);
        }
        day_long_sample(
            day,
            Measurement::Distance {
                meters: self.distance_metres,
            },
        )
        .map(Some)
    }

    /// Kilocalories as the app treats them: activity energy, with no resting share added.
    fn energy_sample(&self, day: LocalDay) -> Result<Option<Sample>, InstantOutOfRange> {
        if self.calories_kcal == 0 {
            return Ok(None);
        }
        day_long_sample(
            day,
            Measurement::ActiveEnergy {
                joules: joules_from_kilocalories(self.calories_kcal),
            },
        )
        .map(Some)
    }
}

/// Each total is an unsigned 24-bit little-endian value; FF FF FF means no value yet.
fn packed_total(value: &[u8], index: usize) -> u32 {
    let total = u24_le(value, index * PACKED_FIELD_LENGTH);
    if total == UNSET_FIELD { 0 } else { total }
}

/// The 0xB6 00 form: each total sits in a 4-byte slot of which only the low three bytes count.
pub(super) fn decode_slotted_totals(values: &[u8]) -> Result<ActivityTotals, Error> {
    require_length(values, SLOTTED_TOTALS_LENGTH)?;
    Ok(ActivityTotals {
        steps: slotted_total(values, 0),
        distance_metres: slotted_total(values, 1),
        calories_kcal: slotted_total(values, 2),
        active_time: (values.len() >= SLOTTED_TOTALS_WITH_ACTIVE_TIME_LENGTH)
            .then(|| slotted_total(values, ACTIVE_TIME_FIELD)),
    })
}

fn slotted_total(values: &[u8], index: usize) -> u32 {
    u24_le(values, index * SLOT_FIELD_LENGTH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{LocalDate, UnixSeconds, UtcOffset};

    const TEN_THOUSAND_STEPS_ONE_KM_FIFTY_KCAL: [u8; 9] =
        [0x10, 0x27, 0x00, 0xE8, 0x03, 0x00, 0x32, 0x00, 0x00];
    const SLOTTED_TOTALS: [u8; 12] = [
        0x39, 0x30, 0x00, 0xAA, 0x3D, 0x22, 0x00, 0xBB, 0xB0, 0x01, 0x00, 0xCC,
    ];

    #[test]
    fn decodes_steps_distance_and_calories_as_little_endian_u24() {
        let activity = decode_today_activity(&TEN_THOUSAND_STEPS_ONE_KM_FIFTY_KCAL);

        assert_eq!(
            activity,
            Ok(ActivityTotals {
                steps: 10_000,
                distance_metres: 1_000,
                calories_kcal: 50,
                active_time: None
            })
        );
    }

    #[test]
    fn reads_the_high_byte_of_each_total() {
        let activity = decode_today_activity(&[0, 0, 0x01, 0, 0, 0x02, 0, 0, 0x03]);

        assert_eq!(
            activity,
            Ok(ActivityTotals {
                steps: 65_536,
                distance_metres: 131_072,
                calories_kcal: 196_608,
                active_time: None
            })
        );
    }

    #[test]
    fn reads_an_unset_total_as_zero() {
        let activity =
            decode_today_activity(&[0xFF, 0xFF, 0xFF, 0xE8, 0x03, 0x00, 0x32, 0x00, 0x00]);

        assert_eq!(activity.map(|totals| totals.steps), Ok(0));
    }

    #[test]
    fn reads_active_time_from_the_twelve_byte_form() {
        let mut value = TEN_THOUSAND_STEPS_ONE_KM_FIFTY_KCAL.to_vec();
        value.extend_from_slice(&[0x3C, 0x00, 0x00]);

        assert_eq!(
            decode_today_activity(&value).map(|totals| totals.active_time),
            Ok(Some(60))
        );
    }

    #[test]
    fn rejects_a_value_of_any_other_length() {
        assert_eq!(
            decode_today_activity(&[0; 10]),
            Err(Error::InvalidActivityLength { length: 10 })
        );
    }

    #[test]
    fn ignores_the_high_byte_of_each_four_byte_slot() {
        assert_eq!(
            decode_slotted_totals(&SLOTTED_TOTALS),
            Ok(ActivityTotals {
                steps: 12_345,
                distance_metres: 8_765,
                calories_kcal: 432,
                active_time: None
            })
        );
    }

    #[test]
    fn reads_active_time_from_a_fourth_slot() {
        let mut values = SLOTTED_TOTALS.to_vec();
        values.extend_from_slice(&[0x3D, 0x00, 0x00, 0x00]);

        assert_eq!(
            decode_slotted_totals(&values).map(|totals| totals.active_time),
            Ok(Some(61))
        );
    }

    #[test]
    fn rejects_slotted_totals_without_all_three_slots() {
        assert_eq!(
            decode_slotted_totals(&SLOTTED_TOTALS[..11]),
            Err(Error::PayloadTooShort {
                length: 11,
                minimum: 12
            })
        );
    }

    const NOVEMBER_28_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 28,
        },
        offset: UtcOffset { minutes: 330 },
    };

    #[test]
    fn spreads_a_days_distance_over_the_whole_local_day() {
        let totals = decode_today_activity(&TEN_THOUSAND_STEPS_ONE_KM_FIFTY_KCAL).unwrap();

        assert_eq!(
            totals.distance_sample(NOVEMBER_28_2026_IN_INDIA),
            Ok(Some(Sample {
                start: UnixSeconds(1_795_804_200),
                end: UnixSeconds(1_795_890_600),
                measurement: Measurement::Distance { meters: 1_000 },
            }))
        );
    }

    #[test]
    fn spreads_a_days_kilocalories_over_the_whole_local_day() {
        let totals = decode_today_activity(&TEN_THOUSAND_STEPS_ONE_KM_FIFTY_KCAL).unwrap();

        assert_eq!(
            totals.energy_sample(NOVEMBER_28_2026_IN_INDIA),
            Ok(Some(Sample {
                start: UnixSeconds(1_795_804_200),
                end: UnixSeconds(1_795_890_600),
                measurement: Measurement::ActiveEnergy { joules: 209_200 },
            }))
        );
    }

    #[test]
    fn gives_a_day_with_no_calories_no_sample() {
        let totals =
            decode_today_activity(&[0x10, 0x27, 0x00, 0xE8, 0x03, 0x00, 0xFF, 0xFF, 0xFF]).unwrap();

        assert_eq!(totals.energy_sample(NOVEMBER_28_2026_IN_INDIA), Ok(None));
    }

    #[test]
    fn gives_a_day_with_no_distance_no_sample() {
        let totals =
            decode_today_activity(&[0x10, 0x27, 0x00, 0xFF, 0xFF, 0xFF, 0x32, 0x00, 0x00]).unwrap();

        assert_eq!(totals.distance_sample(NOVEMBER_28_2026_IN_INDIA), Ok(None));
    }

    #[test]
    fn lists_the_distance_then_the_energy_of_a_day() {
        let totals = decode_today_activity(&TEN_THOUSAND_STEPS_ONE_KM_FIFTY_KCAL).unwrap();

        assert_eq!(
            totals
                .day_samples(NOVEMBER_28_2026_IN_INDIA)
                .map(|samples| samples.len()),
            Ok(2)
        );
    }
}
