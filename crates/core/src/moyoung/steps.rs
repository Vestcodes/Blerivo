use super::Error;

const TOTALS_LENGTH: usize = 9;
const TOTALS_WITH_ACTIVE_TIME_LENGTH: usize = 12;
const FIELD_LENGTH: usize = 3;
const UNSET_FIELD: u32 = 0x00FF_FFFF;

/// A day's step, distance and calorie totals, as the FEE1 counter and the day history send them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityTotals {
    pub steps: u32,
    pub distance_metres: u32,
    pub calories_kcal: u32,
}

pub fn decode_today_activity(value: &[u8]) -> Result<ActivityTotals, Error> {
    if value.len() != TOTALS_LENGTH && value.len() != TOTALS_WITH_ACTIVE_TIME_LENGTH {
        return Err(Error::InvalidActivityLength {
            length: value.len(),
        });
    }
    Ok(ActivityTotals {
        steps: read_total(value, 0),
        distance_metres: read_total(value, 1),
        calories_kcal: read_total(value, 2),
    })
}

/// Each total is an unsigned 24-bit little-endian value; FF FF FF means no value yet.
fn read_total(value: &[u8], index: usize) -> u32 {
    let start = index * FIELD_LENGTH;
    let bytes = &value[start..start + FIELD_LENGTH];
    let total = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]);
    if total == UNSET_FIELD { 0 } else { total }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEN_THOUSAND_STEPS_ONE_KM_FIFTY_KCAL: [u8; 9] =
        [0x10, 0x27, 0x00, 0xE8, 0x03, 0x00, 0x32, 0x00, 0x00];

    #[test]
    fn decodes_steps_distance_and_calories_as_little_endian_u24() {
        let activity = decode_today_activity(&TEN_THOUSAND_STEPS_ONE_KM_FIFTY_KCAL);

        assert_eq!(
            activity,
            Ok(ActivityTotals {
                steps: 10_000,
                distance_metres: 1_000,
                calories_kcal: 50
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
                calories_kcal: 196_608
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
    fn accepts_the_twelve_byte_form_with_active_time() {
        let mut value = TEN_THOUSAND_STEPS_ONE_KM_FIFTY_KCAL.to_vec();
        value.extend_from_slice(&[0x3C, 0x00, 0x00]);

        assert_eq!(
            decode_today_activity(&value).map(|totals| totals.steps),
            Ok(10_000)
        );
    }

    #[test]
    fn rejects_a_value_of_any_other_length() {
        assert_eq!(
            decode_today_activity(&[0; 10]),
            Err(Error::InvalidActivityLength { length: 10 })
        );
    }
}
