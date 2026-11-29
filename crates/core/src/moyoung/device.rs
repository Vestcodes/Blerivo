use super::{Error, encode_frame};

const DEVICE_INFO_COMMAND: u8 = 0x5A;
const PROTOCOL_STRING: u8 = 0x00;
const FIRMWARE_VERSION: u8 = 0x01;
const DFU_STATUS: u8 = 0x02;
const UI_VERSION: u8 = 0x04;
const DFU_STATUS_QUERY: [u8; 3] = [DFU_STATUS, 0x00, 0x00];
const DFU_STATE_LENGTH: usize = 1;
const DFU_TYPE_LENGTH: usize = 2;
const NORMAL_FIRMWARE: u8 = 0;
const V2_PROTOCOL: &str = "MOYOUNG-V2";
const V3_PROTOCOL: &str = "MOYOUNG-V3";

/// V1 writes without response and skips the MTU request; V2 and V3 share the command set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolVersion {
    V1,
    V2,
    V3,
}

/// Reads the 2A29 manufacturer string or the 0x5A 00 reply; any other string means V1.
pub fn protocol_version(protocol_string: &str) -> ProtocolVersion {
    match protocol_string {
        V2_PROTOCOL => ProtocolVersion::V2,
        V3_PROTOCOL => ProtocolVersion::V3,
        _ => ProtocolVersion::V1,
    }
}

/// A 0x5A reply, keyed by its first byte; free storage and test mode stay raw, as their layout is not documented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceInfo {
    ProtocolString(String),
    FirmwareVersion(String),
    UiVersion(String),
    DfuState { in_dfu_mode: bool },
    DfuType(u8),
    Other { info_type: u8, value: Vec<u8> },
}

pub fn protocol_version_request() -> Vec<u8> {
    device_info_request(&[PROTOCOL_STRING])
}

pub fn firmware_version_request() -> Vec<u8> {
    device_info_request(&[FIRMWARE_VERSION])
}

pub fn dfu_status_request() -> Vec<u8> {
    device_info_request(&DFU_STATUS_QUERY)
}

fn device_info_request(payload: &[u8]) -> Vec<u8> {
    encode_frame(DEVICE_INFO_COMMAND, payload).expect("a short query always fits a frame")
}

pub fn decode_device_info(payload: &[u8]) -> Result<DeviceInfo, Error> {
    let (&info_type, value) = payload.split_first().ok_or(Error::EmptyPayload)?;
    let text = || String::from_utf8_lossy(value).into_owned();
    Ok(match (info_type, value.len()) {
        (PROTOCOL_STRING, _) => DeviceInfo::ProtocolString(text()),
        (FIRMWARE_VERSION, _) => DeviceInfo::FirmwareVersion(text()),
        (UI_VERSION, _) => DeviceInfo::UiVersion(text()),
        (DFU_STATUS, DFU_STATE_LENGTH) => DeviceInfo::DfuState {
            in_dfu_mode: value[0] > NORMAL_FIRMWARE,
        },
        (DFU_STATUS, DFU_TYPE_LENGTH) => DeviceInfo::DfuType(value[1]),
        _ => DeviceInfo::Other {
            info_type,
            value: value.to_vec(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_moyoung_v2_from_its_protocol_string() {
        assert_eq!(protocol_version("MOYOUNG-V2"), ProtocolVersion::V2);
    }

    #[test]
    fn reads_moyoung_v3_from_its_protocol_string() {
        assert_eq!(protocol_version("MOYOUNG-V3"), ProtocolVersion::V3);
    }

    #[test]
    fn treats_any_other_protocol_string_as_v1() {
        assert_eq!(protocol_version("MOYOUNG"), ProtocolVersion::V1);
    }

    #[test]
    fn builds_the_documented_protocol_version_query() {
        assert_eq!(
            protocol_version_request(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x5A, 0x00]
        );
    }

    #[test]
    fn builds_the_documented_firmware_version_query() {
        assert_eq!(
            firmware_version_request(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x5A, 0x01]
        );
    }

    #[test]
    fn builds_the_documented_dfu_status_query() {
        assert_eq!(
            dfu_status_request(),
            vec![0xFE, 0xEA, 0x10, 0x08, 0x5A, 0x02, 0x00, 0x00]
        );
    }

    #[test]
    fn reads_the_protocol_string_after_the_type_byte() {
        let mut payload = vec![0x00];
        payload.extend_from_slice(b"MOYOUNG-V2");

        assert_eq!(
            decode_device_info(&payload),
            Ok(DeviceInfo::ProtocolString("MOYOUNG-V2".to_owned()))
        );
    }

    #[test]
    fn reads_the_firmware_version_text() {
        let mut payload = vec![0x01];
        payload.extend_from_slice(b"MOY-GKE5-2.0.3");

        assert_eq!(
            decode_device_info(&payload),
            Ok(DeviceInfo::FirmwareVersion("MOY-GKE5-2.0.3".to_owned()))
        );
    }

    #[test]
    fn reads_the_ui_version_text() {
        assert_eq!(
            decode_device_info(&[0x04, b'1', b'2']),
            Ok(DeviceInfo::UiVersion("12".to_owned()))
        );
    }

    #[test]
    fn reads_a_dfu_state_above_zero_as_dfu_mode() {
        assert_eq!(
            decode_device_info(&[0x02, 0x01]),
            Ok(DeviceInfo::DfuState { in_dfu_mode: true })
        );
    }

    #[test]
    fn reads_dfu_state_zero_as_normal_firmware() {
        assert_eq!(
            decode_device_info(&[0x02, 0x00]),
            Ok(DeviceInfo::DfuState { in_dfu_mode: false })
        );
    }

    #[test]
    fn reads_the_dfu_type_from_the_two_byte_form() {
        assert_eq!(
            decode_device_info(&[0x02, 0x00, 0x03]),
            Ok(DeviceInfo::DfuType(3))
        );
    }

    #[test]
    fn keeps_an_undocumented_info_type_raw() {
        assert_eq!(
            decode_device_info(&[0x08, 0x10, 0x00]),
            Ok(DeviceInfo::Other {
                info_type: 8,
                value: vec![0x10, 0x00]
            })
        );
    }

    #[test]
    fn rejects_an_empty_reply() {
        assert_eq!(decode_device_info(&[]), Err(Error::EmptyPayload));
    }
}
