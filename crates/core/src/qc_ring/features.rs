use super::Payload;

const YES: u8 = 1;
const CONTACTS_PER_UNIT: u16 = 10;
const DEFAULT_MAX_CONTACTS: u16 = 20;

/// What the ring supports, from the set-time reply; boAt reads only `temperature` and `hrv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    pub temperature: bool,
    pub watch_faces: bool,
    pub menstruation: bool,
    pub custom_wallpaper: bool,
    pub spo2: bool,
    pub blood_pressure: bool,
    pub one_key_check: bool,
    pub weather: bool,
    pub wechat: bool,
    pub avatar: bool,
    pub new_sleep_protocol: bool,
    pub max_watch_faces: u8,
    pub contacts: bool,
    pub app_measurement: bool,
    pub manual_spo2: bool,
    pub yawei: bool,
    pub manual_heart_rate: bool,
    pub e_card: bool,
    pub location: bool,
    pub music: bool,
    pub rtk_mcu: bool,
    pub e_book: bool,
    pub blood_sugar: bool,
    pub max_contacts: u16,
    pub record: bool,
    pub blood_pressure_setting: bool,
    pub stress: bool,
    pub hrv: bool,
}

/// Bytes 4 to 7 and bit 3 of byte 3 carry nothing the facts name, so they are not read.
pub fn decode_features(payload: &Payload) -> Features {
    let [
        temperature,
        watch_faces,
        menstruation,
        bits_a,
        _,
        _,
        _,
        _,
        new_sleep_protocol,
        max_watch_faces,
        bits_b,
        bits_c,
        max_contacts,
        bits_d,
    ] = *payload;
    Features {
        temperature: temperature == YES,
        watch_faces: watch_faces == YES,
        menstruation: menstruation == YES,
        custom_wallpaper: bit(bits_a, 0),
        spo2: bit(bits_a, 1),
        blood_pressure: bit(bits_a, 2),
        one_key_check: bit(bits_a, 4),
        weather: bit(bits_a, 5),
        wechat: !bit(bits_a, 6),
        avatar: bit(bits_a, 7),
        new_sleep_protocol: new_sleep_protocol == YES,
        max_watch_faces,
        contacts: bit(bits_b, 0),
        app_measurement: bit(bits_b, 5),
        manual_spo2: bit(bits_b, 6),
        yawei: bit(bits_b, 7),
        manual_heart_rate: bit(bits_c, 0),
        e_card: bit(bits_c, 1),
        location: bit(bits_c, 2),
        music: bit(bits_c, 4),
        rtk_mcu: bit(bits_c, 5),
        e_book: bit(bits_c, 6),
        blood_sugar: bit(bits_c, 7),
        max_contacts: contact_capacity(max_contacts),
        record: bit(bits_d, 0),
        blood_pressure_setting: bit(bits_d, 1),
        stress: bit(bits_d, 4),
        hrv: bit(bits_d, 5),
    }
}

fn bit(byte: u8, index: u8) -> bool {
    (byte >> index) & 1 == 1
}

/// Counted in tens; zero means the default of 20.
fn contact_capacity(raw: u8) -> u16 {
    match raw {
        0 => DEFAULT_MAX_CONTACTS,
        tens => u16::from(tens) * CONTACTS_PER_UNIT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_every_named_flag_from_one_pattern() {
        let payload = [
            0x01, 0x00, 0x01, 0x26, 0xFF, 0xFF, 0xFF, 0xFF, 0x01, 0x06, 0x41, 0x25, 0x05, 0x30,
        ];

        assert_eq!(
            decode_features(&payload),
            Features {
                temperature: true,
                watch_faces: false,
                menstruation: true,
                custom_wallpaper: false,
                spo2: true,
                blood_pressure: true,
                one_key_check: false,
                weather: true,
                wechat: true,
                avatar: false,
                new_sleep_protocol: true,
                max_watch_faces: 6,
                contacts: true,
                app_measurement: false,
                manual_spo2: true,
                yawei: false,
                manual_heart_rate: true,
                e_card: false,
                location: true,
                music: false,
                rtk_mcu: true,
                e_book: false,
                blood_sugar: false,
                max_contacts: 50,
                record: false,
                blood_pressure_setting: false,
                stress: true,
                hrv: true,
            }
        );
    }

    #[test]
    fn decodes_every_named_flag_from_the_inverted_pattern() {
        let payload = [
            0x00, 0x01, 0x00, 0xD9, 0x00, 0x00, 0x00, 0x00, 0x00, 0x09, 0xBE, 0xDA, 0xFA, 0xCF,
        ];

        assert_eq!(
            decode_features(&payload),
            Features {
                temperature: false,
                watch_faces: true,
                menstruation: false,
                custom_wallpaper: true,
                spo2: false,
                blood_pressure: false,
                one_key_check: true,
                weather: false,
                wechat: false,
                avatar: true,
                new_sleep_protocol: false,
                max_watch_faces: 9,
                contacts: false,
                app_measurement: true,
                manual_spo2: false,
                yawei: true,
                manual_heart_rate: false,
                e_card: true,
                location: false,
                music: true,
                rtk_mcu: false,
                e_book: true,
                blood_sugar: true,
                max_contacts: 2_500,
                record: true,
                blood_pressure_setting: true,
                stress: false,
                hrv: false,
            }
        );
    }

    #[test]
    fn reads_a_zero_contact_capacity_as_twenty() {
        assert_eq!(decode_features(&[0; 14]).max_contacts, 20);
    }
}
