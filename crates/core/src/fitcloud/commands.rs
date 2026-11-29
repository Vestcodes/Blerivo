use super::clock::BitField;
use super::{Error, Packet, UserId, encode_packet};

const SETTINGS_COMMAND: u8 = 0x02;
const AUTH_COMMAND: u8 = 0x03;
const BIND_KEY: u8 = 0x11;
const BIND_RESULT_KEY: u8 = 0x12;
const LOGIN_KEY: u8 = 0x13;
const LOGIN_RESULT_KEY: u8 = 0x14;
const UNBIND_KEY: u8 = 0x15;
const UNBIND_RESULT_KEY: u8 = 0x16;
const USER_PROFILE_KEY: u8 = 0x05;
const SDK_FUNCTIONS_KEY: u8 = 0x50;
const ACCEPTED: u8 = 0x00;
/// Bits 0 to 2 set, as the vendor SDK announces them; the facts do not name the functions.
const SDK_FUNCTIONS: [u8; 4] = [0x00, 0x00, 0x00, 0x07];
const MALE: u32 = 1 << 31;
const AGE: BitField = BitField::new("age", 7, 24);
const HEIGHT: BitField = BitField::new("height", 9, 15);
const WEIGHT: BitField = BitField::new("weight", 10, 5);
const MILLIMETRES_PER_HALF_CENTIMETRE: u32 = 5;
const GRAMS_PER_HALF_KILOGRAM: u32 = 500;

/// Pairs the watch with this user. It always goes plain, and the watch then decides whether to encrypt.
pub fn bind_request(user_id: &UserId) -> Vec<u8> {
    encode_packet(AUTH_COMMAND, BIND_KEY, user_id.as_bytes())
        .expect("a 32-byte user id always fits a packet")
}

/// Reconnects to a watch already bound to this user. It always goes plain.
pub fn login_request(user_id: &UserId) -> Vec<u8> {
    encode_packet(AUTH_COMMAND, LOGIN_KEY, user_id.as_bytes())
        .expect("a 32-byte user id always fits a packet")
}

pub fn unbind_request() -> Vec<u8> {
    encode_packet(AUTH_COMMAND, UNBIND_KEY, &[]).expect("an empty value always fits a packet")
}

/// Status 0 means bound; the watch refuses with 2, 3 or 5, reasons the facts do not name.
pub fn decode_bind_result(packet: &Packet) -> Result<(), Error> {
    status(packet.value_of(AUTH_COMMAND, BIND_RESULT_KEY)?)
}

/// Status 0 means logged in; 1 means the watch is not bound to this user, so bind instead.
pub fn decode_login_result(packet: &Packet) -> Result<(), Error> {
    status(packet.value_of(AUTH_COMMAND, LOGIN_RESULT_KEY)?)
}

pub fn decode_unbind_result(packet: &Packet) -> Result<(), Error> {
    status(packet.value_of(AUTH_COMMAND, UNBIND_RESULT_KEY)?)
}

fn status(value: &[u8]) -> Result<(), Error> {
    match value.first() {
        Some(&ACCEPTED) => Ok(()),
        Some(&status) => Err(Error::Rejected { status }),
        None => Err(Error::ValueTooShort {
            length: 0,
            minimum: 1,
        }),
    }
}

/// Announces the phone's SDK functions, the step after login.
pub fn sdk_functions_request() -> Vec<u8> {
    encode_packet(SETTINGS_COMMAND, SDK_FUNCTIONS_KEY, &SDK_FUNCTIONS)
        .expect("a 4-byte value always fits a packet")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sex {
    Male,
    Female,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserProfile {
    pub sex: Sex,
    pub age_years: u8,
    pub height_millimetres: u16,
    pub weight_grams: u32,
}

/// Bit 31 male, 30-24 age, 23-15 height in half centimetres, 14-5 weight in half kilograms, both rounded
/// down; ages from 128, heights from 256 cm and weights from 512 kg do not fit.
pub fn user_profile_request(profile: UserProfile) -> Result<Vec<u8>, Error> {
    let half_centimetres = u32::from(profile.height_millimetres) / MILLIMETRES_PER_HALF_CENTIMETRE;
    let half_kilograms = profile.weight_grams / GRAMS_PER_HALF_KILOGRAM;
    let word = sex_bit(profile.sex)
        | AGE.pack(u32::from(profile.age_years))?
        | HEIGHT.pack(half_centimetres)?
        | WEIGHT.pack(half_kilograms)?;
    encode_packet(SETTINGS_COMMAND, USER_PROFILE_KEY, &word.to_be_bytes())
}

fn sex_bit(sex: Sex) -> u32 {
    match sex {
        Sex::Male => MALE,
        Sex::Female => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AVERAGE_MAN: UserProfile = UserProfile {
        sex: Sex::Male,
        age_years: 30,
        height_millimetres: 1_750,
        weight_grams: 70_000,
    };

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn reply(key: u8, value: &[u8]) -> Packet {
        Packet {
            command: AUTH_COMMAND,
            key,
            value: value.to_vec(),
        }
    }

    #[test]
    fn binds_with_the_padded_user_id() {
        assert_eq!(
            bind_request(&UserId::new("noise-user-1234")),
            hex("03001100206e6f6973652d757365722d313233340000000000000000000000000000000000")
        );
    }

    #[test]
    fn logs_in_with_the_padded_user_id() {
        assert_eq!(
            login_request(&UserId::new("noise-user-1234")),
            hex("03001300206e6f6973652d757365722d313233340000000000000000000000000000000000")
        );
    }

    #[test]
    fn builds_the_documented_unbind_request() {
        assert_eq!(unbind_request(), vec![0x03, 0x00, 0x15, 0x00, 0x00]);
    }

    #[test]
    fn accepts_a_bind_result_of_zero() {
        assert_eq!(decode_bind_result(&reply(0x12, &[0x00])), Ok(()));
    }

    #[test]
    fn surfaces_a_refused_bind() {
        assert_eq!(
            decode_bind_result(&reply(0x12, &[0x03])),
            Err(Error::Rejected { status: 3 })
        );
    }

    #[test]
    fn surfaces_a_login_for_an_unbound_user() {
        assert_eq!(
            decode_login_result(&reply(0x14, &[0x01])),
            Err(Error::Rejected { status: 1 })
        );
    }

    #[test]
    fn reads_the_unbind_result_from_key_0x16() {
        assert_eq!(decode_unbind_result(&reply(0x16, &[0x00])), Ok(()));
    }

    #[test]
    fn rejects_an_empty_result() {
        assert_eq!(
            decode_login_result(&reply(0x14, &[])),
            Err(Error::ValueTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    #[test]
    fn builds_the_documented_sdk_functions_request() {
        assert_eq!(sdk_functions_request(), hex("020050000400000007"));
    }

    #[test]
    fn packs_a_male_profile() {
        assert_eq!(
            user_profile_request(AVERAGE_MAN),
            Ok(hex("02000500049eaf1180"))
        );
    }

    #[test]
    fn packs_a_female_profile_with_half_units() {
        let woman = UserProfile {
            sex: Sex::Female,
            age_years: 25,
            height_millimetres: 1_625,
            weight_grams: 55_500,
        };

        assert_eq!(user_profile_request(woman), Ok(hex("020005000419a28de0")));
    }

    #[test]
    fn packs_the_largest_profile_that_fits() {
        let largest = UserProfile {
            sex: Sex::Female,
            age_years: 127,
            height_millimetres: 2_559,
            weight_grams: 511_999,
        };

        assert_eq!(user_profile_request(largest), Ok(hex("02000500047fffffe0")));
    }

    #[test]
    fn rejects_an_age_beyond_seven_bits() {
        let profile = UserProfile {
            age_years: 128,
            ..AVERAGE_MAN
        };

        assert_eq!(
            user_profile_request(profile),
            Err(Error::ValueOutOfRange {
                field: "age",
                value: 128
            })
        );
    }

    #[test]
    fn rejects_a_height_of_256_cm() {
        let profile = UserProfile {
            height_millimetres: 2_560,
            ..AVERAGE_MAN
        };

        assert_eq!(
            user_profile_request(profile),
            Err(Error::ValueOutOfRange {
                field: "height",
                value: 512
            })
        );
    }

    #[test]
    fn rejects_a_weight_of_512_kg() {
        let profile = UserProfile {
            weight_grams: 512_000,
            ..AVERAGE_MAN
        };

        assert_eq!(
            user_profile_request(profile),
            Err(Error::ValueOutOfRange {
                field: "weight",
                value: 1_024
            })
        );
    }
}
