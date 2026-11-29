use super::bytes::{array_at, byte_at, u16_at, u32_at};
use super::{Error, ShortFrame, encode_short_frame};
use crate::time::LocalDateTime;

const GET_COMMAND: u8 = 0x02;
const DEVICE_INFO_KEY: u8 = 0x01;
const FUNCTION_TABLE_KEY: u8 = 0x02;
const EXTENDED_FUNCTION_TABLE_KEY: u8 = 0x07;
const FUNCTION_TABLE_V2_KEY: u8 = 0x09;
const VERSION_INFO_KEY: u8 = 0x11;
const BATTERY_INFO_KEY: u8 = 0x05;
const REALTIME_DATA_KEY: u8 = 0xA0;

const DEVICE_ID_OFFSET: usize = 0;
const FIRMWARE_VERSION_OFFSET: usize = 2;
const RUN_MODE_OFFSET: usize = 3;
const BATTERY_STATUS_OFFSET: usize = 4;
const ENERGY_OFFSET: usize = 5;
const PAIR_FLAG_OFFSET: usize = 6;
const REBOOT_FLAG_OFFSET: usize = 7;
const HAS_DETAIL_VERSION_OFFSET: usize = 8;
const BIND_CONFIRM_OFFSET: usize = 9;
const PLATFORM_OFFSET: usize = 10;
const RESOURCE_FLAG_OFFSET: usize = 11;
const PROTOCOL_VERSION_OFFSET: usize = 12;
const BT_STATUS_OFFSET: usize = 14;
const PAIRED: u8 = 1;
const HAS_DETAIL_VERSION: u8 = 1;
const NORMAL_RUN: u8 = 0;
const NO_PENDING_RESOURCES: u8 = 0;
const V3_DEVICE_ID: u16 = 506;
const V3_PROTOCOL_MAJOR: u16 = 3;
const PROTOCOL_MAJOR_SHIFT: u16 = 8;
const FIRST_FUNCTION_TABLE_V2_VERSION: u16 = 777;
const COMMAND_AND_KEY_LENGTH: usize = 2;

const DETAIL_VERSION_OFFSET: usize = 6;
const TEXT_TERMINATORS: [u8; 2] = [0x00, 0xFF];

const CHARGING_TYPE: u8 = 1;
const VOLTAGE_OFFSET: usize = 1;
const BATTERY_REPORTED_STATUS_OFFSET: usize = 3;
const LEVEL_OFFSET: usize = 4;
const LAST_CHARGE_OFFSET: usize = 5;
const LAST_CHARGE_LENGTH: usize = 7;
const NEVER_CHARGED: [u8; LAST_CHARGE_LENGTH] = [0; LAST_CHARGE_LENGTH];

const TOTAL_STEPS_OFFSET: usize = 0;
const TOTAL_CALORIES_OFFSET: usize = 4;
const TOTAL_DISTANCE_OFFSET: usize = 8;
const TOTAL_ACTIVE_TIME_OFFSET: usize = 12;
const HEART_RATE_OFFSET: usize = 16;

/// The 02 01 reply. NoiseFit drops device ids under 500; the vendor states no unit for `raw_energy`, read as
/// battery percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceInfo {
    pub device_id: u16,
    pub firmware_version: u8,
    pub run_mode: u8,
    pub battery_status: u8,
    pub raw_energy: u8,
    pub paired: bool,
    pub reboot_flag: u8,
    pub has_detail_version: bool,
    pub bind_confirm: u8,
    pub platform: u8,
    pub resource_flag: u8,
    pub protocol_version: Option<u16>,
    pub bt_status: Option<u8>,
}

impl DeviceInfo {
    /// The watch must update its firmware before it binds; NoiseFit then stops in DFU mode.
    pub fn needs_forced_update(&self) -> bool {
        self.run_mode != NORMAL_RUN || self.resource_flag != NO_PENDING_RESOURCES
    }

    /// V3 watches sync workouts with 20 xx commands and take a zone offset with the time.
    pub fn uses_v3_protocol(&self) -> bool {
        let v3_major = self
            .protocol_version
            .is_some_and(|version| version >> PROTOCOL_MAJOR_SHIFT == V3_PROTOCOL_MAJOR);
        v3_major || self.device_id == V3_DEVICE_ID
    }
}

/// Feature code `0xGGKKBBMM`: in the GG KK table, frame byte BB (payload byte BB - 2) holds every bit of mask MM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureCode(pub u32);

impl FeatureCode {
    /// Asks for the extended table 02 07.
    pub const EXTENDED_TABLE: FeatureCode = FeatureCode(0x0202_0540);
    /// Stress sync, on watches with an 02 07 table.
    pub const STRESS_SYNC: FeatureCode = FeatureCode(0x0207_0510);
    /// Stress sync, on watches with an 02 09 table instead.
    pub const STRESS_SYNC_V2: FeatureCode = FeatureCode(0x0209_0420);
}

/// A 02 02, 02 07 or 02 09 reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionTable {
    reply: ShortFrame,
}

impl FunctionTable {
    pub fn supports(&self, feature: FeatureCode) -> bool {
        let [command, key, frame_byte, mask] = feature.0.to_be_bytes();
        let same_table = command == self.reply.command && key == self.reply.key;
        let flags = usize::from(frame_byte)
            .checked_sub(COMMAND_AND_KEY_LENGTH)
            .and_then(|index| self.reply.payload.get(index));
        same_table && flags.is_some_and(|flags| flags & mask == mask)
    }
}

impl From<ShortFrame> for FunctionTable {
    fn from(reply: ShortFrame) -> Self {
        FunctionTable { reply }
    }
}

/// Algorithm versions and the firmware's detailed version text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    pub sdk_version: u8,
    pub heart_rate_algorithm: u8,
    pub sleep_algorithm: u8,
    pub step_algorithm: u8,
    pub gesture_algorithm: u8,
    pub pcb_algorithm: u8,
    pub detail_version: String,
}

/// The vendor states no unit for the voltage and no meaning for the status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryInfo {
    pub charging: bool,
    pub raw_voltage: u16,
    pub raw_status: u8,
    pub level_percent: u8,
    pub last_charged_at: Option<LocalDateTime>,
}

/// Today's totals; the vendor states no units for calories, distance or active time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RealtimeData {
    pub total_steps: u32,
    pub raw_total_calories: u32,
    pub raw_total_distance: u32,
    pub raw_total_active_time: u32,
    pub heart_rate_bpm: u8,
}

/// The first command once the link is ready.
pub fn device_info_request() -> Vec<u8> {
    get_request(DEVICE_INFO_KEY)
}

/// The protocol version and bluetooth status are present only when the reply is long enough.
pub fn decode_device_info(payload: &[u8]) -> Result<DeviceInfo, Error> {
    Ok(DeviceInfo {
        device_id: u16_at(payload, DEVICE_ID_OFFSET)?,
        firmware_version: byte_at(payload, FIRMWARE_VERSION_OFFSET)?,
        run_mode: byte_at(payload, RUN_MODE_OFFSET)?,
        battery_status: byte_at(payload, BATTERY_STATUS_OFFSET)?,
        raw_energy: byte_at(payload, ENERGY_OFFSET)?,
        paired: byte_at(payload, PAIR_FLAG_OFFSET)? == PAIRED,
        reboot_flag: byte_at(payload, REBOOT_FLAG_OFFSET)?,
        has_detail_version: byte_at(payload, HAS_DETAIL_VERSION_OFFSET)? == HAS_DETAIL_VERSION,
        bind_confirm: byte_at(payload, BIND_CONFIRM_OFFSET)?,
        platform: byte_at(payload, PLATFORM_OFFSET)?,
        resource_flag: byte_at(payload, RESOURCE_FLAG_OFFSET)?,
        protocol_version: u16_at(payload, PROTOCOL_VERSION_OFFSET).ok(),
        bt_status: byte_at(payload, BT_STATUS_OFFSET).ok(),
    })
}

/// 02 09 from protocol version 777, else 02 02.
pub fn function_table_request(info: &DeviceInfo) -> Vec<u8> {
    let uses_v2_table = info
        .protocol_version
        .is_some_and(|version| version >= FIRST_FUNCTION_TABLE_V2_VERSION);
    if uses_v2_table {
        get_request(FUNCTION_TABLE_V2_KEY)
    } else {
        get_request(FUNCTION_TABLE_KEY)
    }
}

/// Read after 02 02 when it supports `FeatureCode::EXTENDED_TABLE`.
pub fn extended_function_table_request() -> Vec<u8> {
    get_request(EXTENDED_FUNCTION_TABLE_KEY)
}

pub fn version_info_request() -> Vec<u8> {
    get_request(VERSION_INFO_KEY)
}

/// The detail version runs to the first 00 or FF byte.
pub fn decode_version_info(payload: &[u8]) -> Result<VersionInfo, Error> {
    let [
        sdk_version,
        heart_rate_algorithm,
        sleep_algorithm,
        step_algorithm,
        gesture_algorithm,
        pcb_algorithm,
    ] = array_at(payload, 0)?;
    let detail_version = payload[DETAIL_VERSION_OFFSET..]
        .iter()
        .take_while(|byte| !TEXT_TERMINATORS.contains(byte))
        .map(|&byte| char::from(byte))
        .collect();
    Ok(VersionInfo {
        sdk_version,
        heart_rate_algorithm,
        sleep_algorithm,
        step_algorithm,
        gesture_algorithm,
        pcb_algorithm,
        detail_version,
    })
}

pub fn battery_info_request() -> Vec<u8> {
    get_request(BATTERY_INFO_KEY)
}

/// NoiseFit shows the watch as charging when the first byte is 1.
pub fn decode_battery_info(payload: &[u8]) -> Result<BatteryInfo, Error> {
    Ok(BatteryInfo {
        charging: byte_at(payload, 0)? == CHARGING_TYPE,
        raw_voltage: u16_at(payload, VOLTAGE_OFFSET)?,
        raw_status: byte_at(payload, BATTERY_REPORTED_STATUS_OFFSET)?,
        level_percent: byte_at(payload, LEVEL_OFFSET)?,
        last_charged_at: last_charge_at(payload)?,
    })
}

/// All zero when the watch has not been charged.
fn last_charge_at(payload: &[u8]) -> Result<Option<LocalDateTime>, Error> {
    let fields: [u8; LAST_CHARGE_LENGTH] = array_at(payload, LAST_CHARGE_OFFSET)?;
    if fields == NEVER_CHARGED {
        return Ok(None);
    }
    let [year_low, year_high, month, day, hour, minute, second] = fields;
    Ok(Some(LocalDateTime {
        year: u16::from_le_bytes([year_low, year_high]),
        month,
        day,
        hour,
        minute,
        second,
    }))
}

pub fn realtime_data_request() -> Vec<u8> {
    get_request(REALTIME_DATA_KEY)
}

pub fn decode_realtime_data(payload: &[u8]) -> Result<RealtimeData, Error> {
    Ok(RealtimeData {
        total_steps: u32_at(payload, TOTAL_STEPS_OFFSET)?,
        raw_total_calories: u32_at(payload, TOTAL_CALORIES_OFFSET)?,
        raw_total_distance: u32_at(payload, TOTAL_DISTANCE_OFFSET)?,
        raw_total_active_time: u32_at(payload, TOTAL_ACTIVE_TIME_OFFSET)?,
        heart_rate_bpm: byte_at(payload, HEART_RATE_OFFSET)?,
    })
}

fn get_request(key: u8) -> Vec<u8> {
    encode_short_frame(GET_COMMAND, key, &[]).expect("an empty payload fits a frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE_INFO: [u8; 15] = [
        0xFA, 0x01, 0x15, 0x00, 0x01, 0x50, 0x01, 0x00, 0x01, 0x00, 0x02, 0x00, 0x12, 0x03, 0x01,
    ];
    const BATTERY_INFO: [u8; 13] = [
        0x01, 0x0F, 0x10, 0x02, 0x55, 0xEA, 0x07, 0x0B, 0x1C, 0x16, 0x1E, 0x00, 0x01,
    ];

    fn device_info() -> DeviceInfo {
        decode_device_info(&DEVICE_INFO).unwrap()
    }

    fn table(command: u8, key: u8, payload: &[u8]) -> FunctionTable {
        FunctionTable::from(ShortFrame {
            command,
            key,
            payload: payload.to_vec(),
        })
    }

    #[test]
    fn builds_the_documented_get_requests() {
        let requests = [
            device_info_request(),
            extended_function_table_request(),
            version_info_request(),
            battery_info_request(),
            realtime_data_request(),
        ];

        assert_eq!(
            requests,
            [
                vec![0x02, 0x01],
                vec![0x02, 0x07],
                vec![0x02, 0x11],
                vec![0x02, 0x05],
                vec![0x02, 0xA0]
            ]
        );
    }

    #[test]
    fn decodes_every_field_of_the_device_info() {
        assert_eq!(
            device_info(),
            DeviceInfo {
                device_id: 506,
                firmware_version: 0x15,
                run_mode: 0,
                battery_status: 1,
                raw_energy: 80,
                paired: true,
                reboot_flag: 0,
                has_detail_version: true,
                bind_confirm: 0,
                platform: 2,
                resource_flag: 0,
                protocol_version: Some(0x0312),
                bt_status: Some(1),
            }
        );
    }

    #[test]
    fn leaves_out_the_optional_fields_of_a_short_device_info() {
        let info = decode_device_info(&DEVICE_INFO[..12]).unwrap();

        assert_eq!((info.protocol_version, info.bt_status), (None, None));
    }

    #[test]
    fn rejects_a_device_info_without_its_resource_flag() {
        assert_eq!(
            decode_device_info(&DEVICE_INFO[..11]),
            Err(Error::PayloadTooShort {
                length: 11,
                needed: 12
            })
        );
    }

    #[test]
    fn forces_an_update_when_the_run_mode_or_resource_flag_is_set() {
        let normal = device_info();
        let run_mode = DeviceInfo {
            run_mode: 1,
            ..normal
        };
        let resources = DeviceInfo {
            resource_flag: 1,
            ..normal
        };

        assert_eq!(
            [normal, run_mode, resources].map(|info| info.needs_forced_update()),
            [false, true, true]
        );
    }

    #[test]
    fn treats_protocol_major_3_or_device_id_506_as_v3() {
        let by_device_id = DeviceInfo {
            protocol_version: Some(0x0212),
            ..device_info()
        };
        let by_major = DeviceInfo {
            device_id: 507,
            ..device_info()
        };
        let neither = DeviceInfo {
            protocol_version: Some(0x0212),
            ..by_major
        };

        assert_eq!(
            [by_device_id, by_major, neither].map(|info| info.uses_v3_protocol()),
            [true, true, false]
        );
    }

    #[test]
    fn reads_the_v2_function_table_from_protocol_version_777() {
        let versions = [Some(777), Some(776), None];
        let requests = versions.map(|protocol_version| {
            function_table_request(&DeviceInfo {
                protocol_version,
                ..device_info()
            })
        });

        assert_eq!(
            requests,
            [vec![0x02, 0x09], vec![0x02, 0x02], vec![0x02, 0x02]]
        );
    }

    #[test]
    fn finds_the_documented_feature_bits() {
        let supported = [
            table(0x02, 0x02, &[0, 0, 0, 0x40]).supports(FeatureCode::EXTENDED_TABLE),
            table(0x02, 0x07, &[0, 0, 0, 0x10]).supports(FeatureCode::STRESS_SYNC),
            table(0x02, 0x09, &[0, 0, 0x20]).supports(FeatureCode::STRESS_SYNC_V2),
        ];

        assert_eq!(supported, [true, true, true]);
    }

    #[test]
    fn refuses_a_feature_missing_one_of_its_bits() {
        let partial = table(0x02, 0x09, &[0, 0, 0x20]);

        assert!(!partial.supports(FeatureCode(0x0209_0430)));
    }

    #[test]
    fn refuses_a_feature_of_another_table() {
        let other_table = table(0x02, 0x02, &[0, 0, 0x20]);

        assert!(!other_table.supports(FeatureCode::STRESS_SYNC_V2));
    }

    #[test]
    fn refuses_a_feature_beyond_the_bitmap() {
        assert!(!table(0x02, 0x09, &[0, 0]).supports(FeatureCode::STRESS_SYNC_V2));
    }

    #[test]
    fn refuses_a_feature_on_the_command_or_key_byte() {
        assert!(!table(0x02, 0x09, &[0xFF]).supports(FeatureCode(0x0209_0101)));
    }

    #[test]
    fn decodes_the_version_info_up_to_its_terminator() {
        let payload = [
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x31, 0x2E, 0x30, 0x2E, 0x32, 0x31, 0x30, 0x38,
            0x00, 0x41,
        ];

        assert_eq!(
            decode_version_info(&payload),
            Ok(VersionInfo {
                sdk_version: 1,
                heart_rate_algorithm: 2,
                sleep_algorithm: 3,
                step_algorithm: 4,
                gesture_algorithm: 5,
                pcb_algorithm: 6,
                detail_version: "1.0.2108".to_owned(),
            })
        );
    }

    #[test]
    fn ends_the_detail_version_at_an_ff_byte() {
        let payload = [1, 2, 3, 4, 5, 6, 0x37, 0xFF, 0x38];

        assert_eq!(
            decode_version_info(&payload).map(|info| info.detail_version),
            Ok("7".to_owned())
        );
    }

    #[test]
    fn decodes_the_battery_info() {
        assert_eq!(
            decode_battery_info(&BATTERY_INFO),
            Ok(BatteryInfo {
                charging: true,
                raw_voltage: 4111,
                raw_status: 2,
                level_percent: 85,
                last_charged_at: Some(LocalDateTime {
                    year: 2026,
                    month: 11,
                    day: 28,
                    hour: 22,
                    minute: 30,
                    second: 0,
                }),
            })
        );
    }

    #[test]
    fn reads_a_type_other_than_1_as_not_charging() {
        let mut not_charging = BATTERY_INFO;
        not_charging[0] = 2;

        assert_eq!(
            decode_battery_info(&not_charging).map(|info| info.charging),
            Ok(false)
        );
    }

    #[test]
    fn reads_an_all_zero_last_charge_as_none() {
        let mut never_charged = BATTERY_INFO;
        never_charged[5..12].fill(0);

        assert_eq!(
            decode_battery_info(&never_charged).map(|info| info.last_charged_at),
            Ok(None)
        );
    }

    #[test]
    fn decodes_the_realtime_totals() {
        let payload = [
            0x38, 0x15, 0x00, 0x00, 0xD2, 0x00, 0x00, 0x00, 0x3C, 0x0F, 0x00, 0x00, 0x2D, 0x00,
            0x00, 0x00, 0x48,
        ];

        assert_eq!(
            decode_realtime_data(&payload),
            Ok(RealtimeData {
                total_steps: 5432,
                raw_total_calories: 210,
                raw_total_distance: 3900,
                raw_total_active_time: 45,
                heart_rate_bpm: 72,
            })
        );
    }
}
