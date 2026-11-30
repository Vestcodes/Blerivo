use std::collections::BTreeSet;
use std::ops::Range;

use super::{Error, Packet, encode_packet};

const SETTINGS_COMMAND: u8 = 0x02;
const BATTERY_KEY: u8 = 0x1B;
const BATTERY_REPLY_KEY: u8 = 0x1C;
const CONFIG_KEY: u8 = 0x20;
const CONFIG_REPLY_KEY: u8 = 0x21;
const DEVICE_MESSAGE_KEY: u8 = 0xCA;
const EXTRA_FIRMWARE_KEY: u8 = 0xE7;
const EXTRA_FIRMWARE_REPLY_KEY: u8 = 0xE8;
const BATTERY_MESSAGE: u8 = 0x01;
const BATTERY_MESSAGE_SKIPPED_BYTES: usize = 2;
const CHARGING: u8 = 0x01;
const BATTERY_STATUS_LENGTH: usize = 3;
const DEVICE_INFO_TYPE: u8 = 0x11;
const SUB_TLV_HEADER_LENGTH: usize = 2;
const DEVICE_INFO_MINIMUM_LENGTH: usize = 38;
const MODEL_ID: Range<usize> = 0..6;
const FIRST_FEATURES: Range<usize> = 6..10;
const FIRMWARE: Range<usize> = 24..28;
const SECOND_FEATURES: Range<usize> = 32..38;
const EXTENDED_FEATURE_COUNT_OFFSET: usize = 38;
const FIRST_FEATURES_BASE: u16 = 0;
const SECOND_FEATURES_BASE: u16 = 256;
const EXTENDED_FEATURES_BASE: u16 = 512;
const BITS_PER_BYTE: u16 = 8;
const LOW_NIBBLE: u8 = 0x0F;
const NIBBLE_BITS: u8 = 4;
/// Features whose bit is set when the watch lacks them.
const INVERTED_FEATURES: [Feature; 3] = [Feature(18), Feature(256), Feature(294)];

pub fn battery_request() -> Vec<u8> {
    encode_packet(SETTINGS_COMMAND, BATTERY_KEY, &[]).expect("an empty value always fits a packet")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    pub charging: bool,
    pub battery_count: u8,
    pub percent: u8,
}

/// `[charging][battery count][percent]`.
pub fn decode_battery(packet: &Packet) -> Result<BatteryStatus, Error> {
    battery_status(packet.value_of(SETTINGS_COMMAND, BATTERY_REPLY_KEY)?)
}

/// A device message the watch sends on its own; only sub-type 1, a battery change, is decoded.
pub fn decode_battery_message(packet: &Packet) -> Result<Option<BatteryStatus>, Error> {
    let value = packet.value_of(SETTINGS_COMMAND, DEVICE_MESSAGE_KEY)?;
    if value.first() != Some(&BATTERY_MESSAGE) {
        return Ok(None);
    }
    let status = value
        .get(BATTERY_MESSAGE_SKIPPED_BYTES..)
        .unwrap_or_default();
    battery_status(status)
        .map(Some)
        .map_err(|_| Error::ValueTooShort {
            length: value.len(),
            minimum: BATTERY_MESSAGE_SKIPPED_BYTES + BATTERY_STATUS_LENGTH,
        })
}

fn battery_status(value: &[u8]) -> Result<BatteryStatus, Error> {
    let [charging, battery_count, percent, ..] = value else {
        return Err(Error::ValueTooShort {
            length: value.len(),
            minimum: BATTERY_STATUS_LENGTH,
        });
    };
    Ok(BatteryStatus {
        charging: *charging == CHARGING,
        battery_count: *battery_count,
        percent: *percent,
    })
}

/// Reads the device info and every configuration block in one reply.
pub fn config_request() -> Vec<u8> {
    encode_packet(SETTINGS_COMMAND, CONFIG_KEY, &[]).expect("an empty value always fits a packet")
}

/// Asks for extra firmware info, which only watches with feature 552 answer; that reply is not decoded.
pub fn extra_firmware_request() -> Vec<u8> {
    encode_packet(SETTINGS_COMMAND, EXTRA_FIRMWARE_KEY, &[])
        .expect("an empty value always fits a packet")
}

/// The 02/E8 reply to [`extra_firmware_request`], which the session awaits but does not read.
pub fn is_extra_firmware_reply(packet: &Packet) -> bool {
    packet.is(SETTINGS_COMMAND, EXTRA_FIRMWARE_REPLY_KEY)
}

/// A numbered capability bit; the device info decides every optional message and record size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Feature(pub u16);

impl Feature {
    pub const HEART_RATE_HISTORY: Feature = Feature(0);
    pub const SPO2_HISTORY: Feature = Feature(1);
    pub const BLOOD_PRESSURE_HISTORY: Feature = Feature(2);
    pub const RESPIRATION_HISTORY: Feature = Feature(3);
    pub const TEMPERATURE_HISTORY: Feature = Feature(10);
    pub const STRESS_HISTORY: Feature = Feature(13);
    pub const ECG: Feature = Feature(5);
    pub const BLOOD_PRESSURE_EXTRA_BYTE: Feature = Feature(21);
    pub const MEASURED_HISTORY: Feature = Feature(22);
    pub const STEP_DISTANCE_AND_CALORIES: Feature = Feature(259);
    pub const TIMED_SLEEP: Feature = Feature(268);
    pub const EVENING_SLEEP_DAY: Feature = Feature(522);
    pub const STEP_ACTIVE_MINUTES: Feature = Feature(539);
    pub const HEART_RATE_LIST: Feature = Feature(540);
    pub const EXTRA_FIRMWARE: Feature = Feature(552);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub model_id: [u8; 6],
    pub firmware: [u8; 4],
    features: BTreeSet<Feature>,
}

impl DeviceInfo {
    pub fn supports(&self, feature: Feature) -> bool {
        self.features.contains(&feature)
    }

    /// Hex digits 5, 6 and 7 of the firmware bytes joined by dots, as the vendor app shows the version.
    pub fn firmware_version(&self) -> String {
        let [_, _, third, fourth] = self.firmware;
        format!(
            "{:x}.{:x}.{:x}",
            third & LOW_NIBBLE,
            fourth >> NIBBLE_BITS,
            fourth & LOW_NIBBLE
        )
    }
}

#[cfg(test)]
impl DeviceInfo {
    pub(super) fn with_features(features: &[Feature]) -> Self {
        DeviceInfo {
            model_id: [0; 6],
            firmware: [0; 4],
            features: features.iter().copied().collect(),
        }
    }
}

/// The reply's first sub-TLV `[11][length][device info]`; the configuration blocks after it are not decoded.
pub fn decode_device_info(packet: &Packet) -> Result<DeviceInfo, Error> {
    let value = packet.value_of(SETTINGS_COMMAND, CONFIG_REPLY_KEY)?;
    let [sub_type, length, rest @ ..] = value else {
        return Err(Error::ValueTooShort {
            length: value.len(),
            minimum: SUB_TLV_HEADER_LENGTH,
        });
    };
    if *sub_type != DEVICE_INFO_TYPE {
        return Err(Error::NotDeviceInfo {
            sub_type: *sub_type,
        });
    }
    let length = usize::from(*length);
    let info = rest.get(..length).ok_or(Error::ValueTooShort {
        length: value.len(),
        minimum: SUB_TLV_HEADER_LENGTH + length,
    })?;
    if length < DEVICE_INFO_MINIMUM_LENGTH {
        return Err(Error::ValueTooShort {
            length,
            minimum: DEVICE_INFO_MINIMUM_LENGTH,
        });
    }
    Ok(DeviceInfo {
        model_id: info[MODEL_ID].try_into().expect("six bytes"),
        firmware: info[FIRMWARE].try_into().expect("four bytes"),
        features: features(info)?,
    })
}

/// Bytes 6-9 hold features 0-31 and bytes 32-37 features 256-303, both big-endian; byte 38 counts the bytes of
/// features 512 onwards, which run least significant bit first.
fn features(info: &[u8]) -> Result<BTreeSet<Feature>, Error> {
    let extended = extended_feature_bytes(info)?;
    let flagged: BTreeSet<Feature> =
        flagged_bits(info[FIRST_FEATURES].iter().rev(), FIRST_FEATURES_BASE)
            .chain(flagged_bits(
                info[SECOND_FEATURES].iter().rev(),
                SECOND_FEATURES_BASE,
            ))
            .chain(flagged_bits(extended.iter(), EXTENDED_FEATURES_BASE))
            .collect();
    Ok(&flagged ^ &BTreeSet::from(INVERTED_FEATURES))
}

fn extended_feature_bytes(info: &[u8]) -> Result<&[u8], Error> {
    let Some(&count) = info.get(EXTENDED_FEATURE_COUNT_OFFSET) else {
        return Ok(&[]);
    };
    let start = EXTENDED_FEATURE_COUNT_OFFSET + 1;
    let end = start + usize::from(count);
    info.get(start..end).ok_or(Error::ValueTooShort {
        length: info.len(),
        minimum: end,
    })
}

/// Numbers every set bit from `base`, taking bytes from the least significant one up.
fn flagged_bits<'a>(
    bytes_from_least_significant: impl Iterator<Item = &'a u8>,
    base: u16,
) -> impl Iterator<Item = Feature> {
    bytes_from_least_significant
        .zip((base..).step_by(usize::from(BITS_PER_BYTE)))
        .flat_map(|(&byte, first)| {
            (0..BITS_PER_BYTE)
                .filter(move |bit| byte >> bit & 1 == 1)
                .map(move |bit| Feature(first + bit))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn settings(key: u8, value: &[u8]) -> Packet {
        Packet {
            command: SETTINGS_COMMAND,
            key,
            value: value.to_vec(),
        }
    }

    fn device_info() -> DeviceInfo {
        let value = hex(concat!(
            "112b01020304050600040003000000000000000000000000000000000123",
            "000000000000000010080400080018140100"
        ));
        decode_device_info(&settings(CONFIG_REPLY_KEY, &value)).unwrap()
    }

    #[test]
    fn builds_the_documented_battery_query() {
        assert_eq!(battery_request(), vec![0x02, 0x00, 0x1B, 0x00, 0x00]);
    }

    #[test]
    fn decodes_the_battery_reply() {
        assert_eq!(
            decode_battery(&settings(BATTERY_REPLY_KEY, &[0x01, 0x01, 0x5A])),
            Ok(BatteryStatus {
                charging: true,
                battery_count: 1,
                percent: 90
            })
        );
    }

    #[test]
    fn rejects_a_battery_reply_without_a_percentage() {
        assert_eq!(
            decode_battery(&settings(BATTERY_REPLY_KEY, &[0x00, 0x01])),
            Err(Error::ValueTooShort {
                length: 2,
                minimum: 3
            })
        );
    }

    #[test]
    fn reads_a_battery_change_from_bytes_2_to_4_of_a_device_message() {
        assert_eq!(
            decode_battery_message(&settings(
                DEVICE_MESSAGE_KEY,
                &[0x01, 0xFF, 0x00, 0x01, 0x50]
            )),
            Ok(Some(BatteryStatus {
                charging: false,
                battery_count: 1,
                percent: 80
            }))
        );
    }

    #[test]
    fn ignores_a_device_message_of_another_sub_type() {
        assert_eq!(
            decode_battery_message(&settings(DEVICE_MESSAGE_KEY, &[0x02, 0x00])),
            Ok(None)
        );
    }

    #[test]
    fn rejects_a_battery_message_shorter_than_five_bytes() {
        assert_eq!(
            decode_battery_message(&settings(DEVICE_MESSAGE_KEY, &[0x01, 0x00, 0x00, 0x01])),
            Err(Error::ValueTooShort {
                length: 4,
                minimum: 5
            })
        );
    }

    #[test]
    fn builds_the_documented_config_and_extra_firmware_queries() {
        assert_eq!(
            [config_request(), extra_firmware_request()],
            [hex("0200200000"), hex("0200e70000")]
        );
    }

    #[test]
    fn spots_only_the_extra_firmware_reply() {
        assert_eq!(
            [EXTRA_FIRMWARE_REPLY_KEY, EXTRA_FIRMWARE_KEY]
                .map(|key| is_extra_firmware_reply(&settings(key, &[]))),
            [true, false]
        );
    }

    #[test]
    fn reads_the_model_id() {
        assert_eq!(device_info().model_id, [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn shows_the_firmware_as_its_last_three_hex_digits() {
        assert_eq!(device_info().firmware_version(), "1.2.3");
    }

    #[test]
    fn reads_features_from_all_three_bitmaps_and_inverts_18_256_and_294() {
        let info = device_info();
        let probed = [0, 1, 2, 18, 256, 259, 268, 294, 295, 523, 539, 540, 541];

        assert_eq!(
            probed.map(|number| info.supports(Feature(number))),
            [
                true, true, false, false, true, true, true, true, false, true, true, true, false
            ]
        );
    }

    #[test]
    fn rejects_a_reply_that_does_not_start_with_device_info() {
        assert_eq!(
            decode_device_info(&settings(CONFIG_REPLY_KEY, &[0x14, 0x01, 0x00])),
            Err(Error::NotDeviceInfo { sub_type: 0x14 })
        );
    }

    #[test]
    fn rejects_device_info_shorter_than_38_bytes() {
        let mut value = vec![0x11, 37];
        value.extend([0; 37]);

        assert_eq!(
            decode_device_info(&settings(CONFIG_REPLY_KEY, &value)),
            Err(Error::ValueTooShort {
                length: 37,
                minimum: 38
            })
        );
    }

    #[test]
    fn rejects_a_sub_tlv_longer_than_the_reply() {
        assert_eq!(
            decode_device_info(&settings(CONFIG_REPLY_KEY, &[0x11, 38, 0x00])),
            Err(Error::ValueTooShort {
                length: 3,
                minimum: 40
            })
        );
    }

    #[test]
    fn rejects_more_extended_feature_bytes_than_the_info_holds() {
        let mut value = vec![0x11, 39];
        value.extend([0; 38]);
        value.push(2);

        assert_eq!(
            decode_device_info(&settings(CONFIG_REPLY_KEY, &value)),
            Err(Error::ValueTooShort {
                length: 39,
                minimum: 41
            })
        );
    }
}
