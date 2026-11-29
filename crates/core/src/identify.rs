//! Identifies a wearable's protocol from its Bluetooth advertisement.
//!
//! KaHa watches advertise no platform marker, so they are not identified here.

const MOYOUNG_SERVICE_DATA_UUID: u16 = 0xFEEA;
const ZH_SERVICE_DATA_UUID: u16 = 0xFE78;
const MOYOUNG_MINIMUM_LENGTH: usize = 5;
const MOYOUNG_FUNCTION_OFFSET: usize = 5;
const ZH_MINIMUM_LENGTH: usize = 12;
const ZH_FLAGS_OFFSET: usize = 11;
const ZH_BOUND_BIT: u8 = 0b1000_0000;
const ZH_DFU_BIT: u8 = 0b0000_0010;
const ZH_BERRY_BIT: u8 = 0b0000_0001;

/// One service-data entry, without its UUID bytes, as Android, iOS and Web Bluetooth report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceData<'a> {
    pub uuid: u16,
    pub data: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    MoyoungV2,
    ZhApricot,
    ZhBerry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoyoungAdvertisement {
    pub firmware_type: String,
    pub mcu_platform: u8,
    pub chip_id: u8,
    pub function_bits: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZhAdvertisement {
    pub device_type: u16,
    pub firmware_version: u32,
    pub bound: bool,
    pub firmware_update_mode: bool,
    pub protocol: Protocol,
}

pub fn identify(service_data: &[ServiceData<'_>]) -> Option<Protocol> {
    service_data.iter().find_map(|entry| match entry.uuid {
        MOYOUNG_SERVICE_DATA_UUID => parse_moyoung(entry.data).map(|_| Protocol::MoyoungV2),
        ZH_SERVICE_DATA_UUID => parse_zh(entry.data).map(|advertisement| advertisement.protocol),
        _ => None,
    })
}

/// FEEA: firmware type (3 ASCII letters), MCU platform, chip id, then feature bits (u16 LE) when present.
pub fn parse_moyoung(data: &[u8]) -> Option<MoyoungAdvertisement> {
    if data.len() < MOYOUNG_MINIMUM_LENGTH {
        return None;
    }
    let function_bits = data
        .get(MOYOUNG_FUNCTION_OFFSET..MOYOUNG_FUNCTION_OFFSET + 2)
        .map(|bits| u16::from_le_bytes([bits[0], bits[1]]));
    Some(MoyoungAdvertisement {
        firmware_type: String::from_utf8_lossy(&data[..3]).into_owned(),
        mcu_platform: data[3],
        chip_id: data[4],
        function_bits,
    })
}

/// FE78: MAC, device type (u16 LE), firmware version (u24 BE), then a flag byte whose bit 0 picks Berry.
pub fn parse_zh(data: &[u8]) -> Option<ZhAdvertisement> {
    if data.len() < ZH_MINIMUM_LENGTH {
        return None;
    }
    let flags = data[ZH_FLAGS_OFFSET];
    let protocol = if flags & ZH_BERRY_BIT == 0 {
        Protocol::ZhApricot
    } else {
        Protocol::ZhBerry
    };
    Some(ZhAdvertisement {
        device_type: u16::from_le_bytes([data[6], data[7]]),
        firmware_version: u32::from_be_bytes([0, data[8], data[9], data[10]]),
        bound: flags & ZH_BOUND_BIT != 0,
        firmware_update_mode: flags & ZH_DFU_BIT != 0,
        protocol,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOYOUNG_DATA: [u8; 7] = [b'V', b'K', b'H', 0x03, 0x01, 0x00, 0x08];

    fn zh_data(flags: u8) -> [u8; 12] {
        [
            0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x39, 0x30, 0x01, 0x02, 0x03, flags,
        ]
    }

    #[test]
    fn identifies_moyoung_by_feea_service_data() {
        let entries = [ServiceData {
            uuid: 0xFEEA,
            data: &MOYOUNG_DATA,
        }];

        assert_eq!(identify(&entries), Some(Protocol::MoyoungV2));
    }

    #[test]
    fn reads_the_moyoung_firmware_type_platform_chip_and_feature_bits() {
        assert_eq!(
            parse_moyoung(&MOYOUNG_DATA),
            Some(MoyoungAdvertisement {
                firmware_type: "VKH".to_owned(),
                mcu_platform: 3,
                chip_id: 1,
                function_bits: Some(0x0800),
            })
        );
    }

    #[test]
    fn reads_moyoung_data_without_feature_bits() {
        let advertisement = parse_moyoung(&MOYOUNG_DATA[..5]);

        assert_eq!(
            advertisement.map(|advertisement| advertisement.function_bits),
            Some(None)
        );
    }

    #[test]
    fn ignores_moyoung_data_too_short_for_its_header() {
        assert_eq!(parse_moyoung(&MOYOUNG_DATA[..4]), None);
    }

    #[test]
    fn picks_apricot_or_berry_from_bit_0_of_the_zh_flags() {
        let protocols: Vec<_> = [0x00, 0x01]
            .into_iter()
            .map(|flags| {
                identify(&[ServiceData {
                    uuid: 0xFE78,
                    data: &zh_data(flags),
                }])
            })
            .collect();

        assert_eq!(
            protocols,
            vec![Some(Protocol::ZhApricot), Some(Protocol::ZhBerry)]
        );
    }

    #[test]
    fn reads_the_zh_device_type_version_and_flags() {
        assert_eq!(
            parse_zh(&zh_data(0b1000_0010)),
            Some(ZhAdvertisement {
                device_type: 12_345,
                firmware_version: 0x01_02_03,
                bound: true,
                firmware_update_mode: true,
                protocol: Protocol::ZhApricot,
            })
        );
    }

    #[test]
    fn ignores_zh_data_without_the_flag_byte() {
        assert_eq!(parse_zh(&zh_data(0)[..11]), None);
    }

    #[test]
    fn returns_none_for_an_unrecognised_advertisement() {
        let entries = [ServiceData {
            uuid: 0x180D,
            data: &[0x00],
        }];

        assert_eq!(identify(&entries), None);
    }
}
