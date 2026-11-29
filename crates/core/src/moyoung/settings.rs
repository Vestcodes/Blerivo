use super::encode_frame;

const SET_USER_INFO_COMMAND: u8 = 0x12;
const SET_STEP_GOAL_COMMAND: u8 = 0x16;
const SET_TIME_SYSTEM_COMMAND: u8 = 0x17;
const SUPPORT_FUNCTION_COMMAND: u8 = 0x25;
const SUPPORT_FUNCTION_QUERY: u8 = 0xFF;
const ORDER_NOT_SET: u8 = 0xFF;
const NO_FUNCTION: u8 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gender {
    Male = 0,
    Female = 1,
}

/// The profile the app pushes first after every connection; weight is rounded to whole kilograms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserInfo {
    pub height_cm: u8,
    pub weight_kg: u8,
    pub age_years: u8,
    pub gender: Gender,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeSystem {
    TwelveHour = 0,
    TwentyFourHour = 1,
}

/// The watch's menu functions; their ids are not named in the facts, so they stay raw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FunctionMenu {
    OrderNotSet,
    Functions(Vec<u8>),
}

pub fn set_user_info_command(user: UserInfo) -> Vec<u8> {
    let payload = [
        user.height_cm,
        user.weight_kg,
        user.age_years,
        user.gender as u8,
    ];
    encode_frame(SET_USER_INFO_COMMAND, &payload).expect("a profile always fits a frame")
}

pub fn set_step_goal_command(steps: u32) -> Vec<u8> {
    encode_frame(SET_STEP_GOAL_COMMAND, &steps.to_be_bytes())
        .expect("a four-byte payload always fits a frame")
}

pub fn set_time_system_command(system: TimeSystem) -> Vec<u8> {
    encode_frame(SET_TIME_SYSTEM_COMMAND, &[system as u8])
        .expect("a one-byte payload always fits a frame")
}

pub fn support_function_request() -> Vec<u8> {
    encode_frame(SUPPORT_FUNCTION_COMMAND, &[SUPPORT_FUNCTION_QUERY])
        .expect("a one-byte payload always fits a frame")
}

/// A first byte of FF means the display order is not set; otherwise ids above 0 are the functions.
pub fn decode_function_menu(payload: &[u8]) -> FunctionMenu {
    if payload.first() == Some(&ORDER_NOT_SET) {
        return FunctionMenu::OrderNotSet;
    }
    FunctionMenu::Functions(
        payload
            .iter()
            .copied()
            .filter(|id| *id > NO_FUNCTION)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_height_weight_age_and_gender() {
        let user = UserInfo {
            height_cm: 175,
            weight_kg: 70,
            age_years: 30,
            gender: Gender::Female,
        };

        assert_eq!(
            set_user_info_command(user),
            vec![0xFE, 0xEA, 0x10, 0x09, 0x12, 0xAF, 0x46, 0x1E, 0x01]
        );
    }

    #[test]
    fn codes_male_as_zero() {
        assert_eq!(Gender::Male as u8, 0);
    }

    #[test]
    fn sends_the_step_goal_big_endian() {
        assert_eq!(
            set_step_goal_command(10_000),
            vec![0xFE, 0xEA, 0x10, 0x09, 0x16, 0x00, 0x00, 0x27, 0x10]
        );
    }

    #[test]
    fn sends_the_24_hour_clock_as_1() {
        assert_eq!(
            set_time_system_command(TimeSystem::TwentyFourHour),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x17, 0x01]
        );
    }

    #[test]
    fn codes_the_12_hour_clock_as_0() {
        assert_eq!(TimeSystem::TwelveHour as u8, 0);
    }

    #[test]
    fn builds_the_documented_support_function_query() {
        assert_eq!(
            support_function_request(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x25, 0xFF]
        );
    }

    #[test]
    fn keeps_function_ids_above_zero() {
        assert_eq!(
            decode_function_menu(&[0x03, 0x00, 0x07]),
            FunctionMenu::Functions(vec![3, 7])
        );
    }

    #[test]
    fn reads_a_leading_ff_as_an_unset_order() {
        assert_eq!(
            decode_function_menu(&[0xFF, 0x03]),
            FunctionMenu::OrderNotSet
        );
    }
}
