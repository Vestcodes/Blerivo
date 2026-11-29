use super::message::{command_frame, encode_uint};

const USER_INFO: u16 = 4;
const AUTO_CHECK_HEART_RATE: u16 = 17;
const STRESS_MONITOR: u16 = 51;
const SEX_FIELD: u32 = 1;
const AGE_FIELD: u32 = 2;
const HEIGHT_FIELD: u32 = 3;
const WEIGHT_FIELD: u32 = 4;
const HAND_FIELD: u32 = 5;
const HEART_RATE_INTERVAL_FIELD: u32 = 1;
const STRESS_SWITCH_FIELD: u32 = 1;
const STRESS_INTERVAL_FIELD: u32 = 2;
const SWITCH_ON: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sex {
    Male = 0,
    Female = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hand {
    Left = 0,
    Right = 1,
}

/// The profile the watch uses for activity maths; the vendor does not document the unit of `age`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserProfile {
    pub sex: Sex,
    pub age: u8,
    pub height_cm: u16,
    pub weight_grams: u32,
    pub hand: Hand,
}

/// Leaves the skin colour unset, as the vendor app does.
pub fn set_user_profile_request(profile: UserProfile) -> Vec<u8> {
    let mut message = Vec::new();
    encode_uint(SEX_FIELD, profile.sex as u64, &mut message);
    encode_uint(AGE_FIELD, u64::from(profile.age), &mut message);
    encode_uint(HEIGHT_FIELD, u64::from(profile.height_cm), &mut message);
    encode_uint(WEIGHT_FIELD, u64::from(profile.weight_grams), &mut message);
    encode_uint(HAND_FIELD, profile.hand as u64, &mut message);
    command_frame(USER_INFO, &message)
}

/// All-day heart-rate measuring; 0 switches it off. The interval's unit is not documented.
pub fn set_heart_rate_interval_request(interval: u32) -> Vec<u8> {
    let mut message = Vec::new();
    encode_uint(HEART_RATE_INTERVAL_FIELD, u64::from(interval), &mut message);
    command_frame(AUTO_CHECK_HEART_RATE, &message)
}

/// All-day stress monitoring; the interval's unit is not documented.
pub fn stress_monitor_on_request(interval: u32) -> Vec<u8> {
    let mut message = Vec::new();
    encode_uint(STRESS_SWITCH_FIELD, SWITCH_ON, &mut message);
    encode_uint(STRESS_INTERVAL_FIELD, u64::from(interval), &mut message);
    command_frame(STRESS_MONITOR, &message)
}

/// The switch off is zero, which proto3 leaves out, so the message is empty.
pub fn stress_monitor_off_request() -> Vec<u8> {
    command_frame(STRESS_MONITOR, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: UserProfile = UserProfile {
        sex: Sex::Female,
        age: 30,
        height_cm: 165,
        weight_grams: 58_500,
        hand: Hand::Right,
    };

    #[test]
    fn sets_the_user_profile_with_the_weight_in_grams() {
        assert_eq!(
            set_user_profile_request(PROFILE),
            vec![
                0xEA, 0x0F, 0x00, 0x04, 0x00, 0x08, 0x01, 0x10, 0x1E, 0x18, 0xA5, 0x01, 0x20, 0x84,
                0xC9, 0x03, 0x28, 0x01, 0xEF
            ]
        );
    }

    #[test]
    fn leaves_the_zero_codes_of_male_and_left_out() {
        let profile = UserProfile {
            sex: Sex::Male,
            hand: Hand::Left,
            ..PROFILE
        };

        assert_eq!(
            set_user_profile_request(profile),
            vec![
                0xEA, 0x0B, 0x00, 0x04, 0x00, 0x10, 0x1E, 0x18, 0xA5, 0x01, 0x20, 0x84, 0xC9, 0x03,
                0xEF
            ]
        );
    }

    #[test]
    fn sets_the_heart_rate_interval() {
        assert_eq!(
            set_heart_rate_interval_request(10),
            vec![0xEA, 0x04, 0x00, 0x11, 0x00, 0x08, 0x0A, 0xEF]
        );
    }

    #[test]
    fn switches_stress_monitoring_on_with_its_interval() {
        assert_eq!(
            stress_monitor_on_request(30),
            vec![0xEA, 0x06, 0x00, 0x33, 0x00, 0x08, 0x01, 0x10, 0x1E, 0xEF]
        );
    }

    #[test]
    fn switches_stress_monitoring_off_with_an_empty_message() {
        assert_eq!(
            stress_monitor_off_request(),
            vec![0xEA, 0x02, 0x00, 0x33, 0x00, 0xEF]
        );
    }
}
