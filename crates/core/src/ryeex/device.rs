use super::message::flag;
use super::{Channel, Cmd, Error, Request};
use crate::protobuf::{
    decode_fields, encode_bytes_field, encode_int32_field, encode_varint_field, find_all_bytes,
    find_all_varints, find_bytes,
};
use crate::ryeex_family::{bytes, int32, number, numbers, text};

const STATUS_DID_FIELD: u32 = 1;
const SE_ACTIVATED_FIELD: u32 = 2;
const RYEEX_CERT_ACTIVATED_FIELD: u32 = 3;
const MI_CERT_ACTIVATED_FIELD: u32 = 4;
const RYEEX_BOUND_FIELD: u32 = 5;
const MI_BOUND_FIELD: u32 = 6;
const PB_MAX_FIELD: u32 = 7;
const BLE_CONN_INTERVAL_FIELD: u32 = 8;
const STATUS_FW_VER_FIELD: u32 = 9;
const MI_DID_FIELD: u32 = 10;
const ACCEPT_SEC_SUITE_FIELD: u32 = 11;
const RYEEX_UID_FIELD: u32 = 12;
const CHECK_STATUS_FIELD: u32 = 13;
const DEVICE_MTU_FIELD: u32 = 14;
const FEATURE_VERSION_FIELD: u32 = 15;
const HAS_FEATURE_CAP_FIELD: u32 = 16;
const UPLOAD_DATA_DAYS_FIELD: u32 = 17;
const UPLOAD_DATA_TYPE_FIELD: u32 = 18;
const PID_FIELD: u32 = 19;
const SUPPORT_FEATURE_FIELD: u32 = 20;
const SUPPORT_FEATURES_FIELD: u32 = 1;
const CAPABILITIES_FIELD: u32 = 1;
const CAPABILITY_TYPE_FIELD: u32 = 1;
const CAPABILITY_VERSIONS_FIELD: u32 = 2;
const BIND_ACK_CODE_FIELD: u32 = 1;
const INFO_DID_FIELD: u32 = 1;
const INFO_MAC_FIELD: u32 = 2;
const INFO_MODEL_FIELD: u32 = 3;
const INFO_FW_VER_FIELD: u32 = 4;
const INFO_UID_FIELD: u32 = 5;
const CREDENTIAL_SN_FIELD: u32 = 1;
const CREDENTIAL_NONCE_FIELD: u32 = 2;
const CREDENTIAL_DID_FIELD: u32 = 3;
const CREDENTIAL_SIGN_FIELD: u32 = 4;
const CREDENTIAL_SIGN_VER_FIELD: u32 = 5;
const BIND_ERROR_FIELD: u32 = 1;
const BIND_UID_FIELD: u32 = 2;
const RUN_MAIN_STATE_FIELD: u32 = 1;
const RUN_SPORT_ID_FIELD: u32 = 2;
const RUN_TRACK_FIELD: u32 = 3;
const TYPE_FIELD: u32 = 1;
/// AppGetDeviceStatusType APP_WYZE and PhoneAppInfo type, the only values the vendor app sends.
const APP_TYPE: u64 = 1;
const BIND_SUCCEEDED: i32 = 0;
const BIND_FAILED: i32 = -1;
/// The uid the vendor app sends when it has none.
const EMPTY_UID: &str = "0";

/// OPEN, first on every connect, before any authentication.
pub fn get_device_status() -> Request {
    let mut body = Vec::new();
    encode_varint_field(TYPE_FIELD, APP_TYPE, &mut body);
    Request {
        cmd: Cmd::DEV_GET_DEV_STATUS,
        channel: Channel::Open,
        body,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub did: String,
    pub mi_did: String,
    /// Sent back in the bind result.
    pub ryeex_uid: String,
    /// The vendor app strips its spaces.
    pub firmware_version: String,
    pub feature_version: String,
    /// The vendor app reports firmware id 10000 + pid.
    pub product_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activation {
    pub secure_element: bool,
    pub ryeex_certificate: bool,
    pub mi_certificate: bool,
}

/// A new bind stops when `ryeex` is true, a login when it is false.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindFlags {
    pub ryeex: bool,
    pub mi: bool,
}

/// `pb_max` sets the RbpMsg part length and `device_mtu` the chunk size; the interval's unit is not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceLimits {
    pub pb_max: u32,
    pub device_mtu: u32,
    pub ble_connection_interval: u32,
}

/// Neither is read by the vendor app and the facts give no meaning or unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadData {
    pub days: u32,
    pub kind: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceFeature {
    WeatherAqi,
    Other(u64),
}

impl From<u64> for DeviceFeature {
    fn from(code: u64) -> Self {
        match code {
            1 => DeviceFeature::WeatherAqi,
            other => DeviceFeature::Other(other),
        }
    }
}

/// `check_status` 1 means watch resources are missing; with `has_feature_capability`, ask for it next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceStatus {
    pub identity: DeviceIdentity,
    pub activation: Activation,
    pub bound: BindFlags,
    pub limits: DeviceLimits,
    pub accepted_security_suites: Vec<u32>,
    pub check_status: i32,
    pub has_feature_capability: bool,
    pub upload_data: UploadData,
    pub features: Vec<DeviceFeature>,
}

pub fn decode_device_status(value: &[u8]) -> Result<DeviceStatus, Error> {
    let fields = decode_fields(value)?;
    let support = decode_fields(find_bytes(&fields, SUPPORT_FEATURE_FIELD).unwrap_or_default())?;
    Ok(DeviceStatus {
        identity: DeviceIdentity {
            did: text(&fields, STATUS_DID_FIELD),
            mi_did: text(&fields, MI_DID_FIELD),
            ryeex_uid: text(&fields, RYEEX_UID_FIELD),
            firmware_version: text(&fields, STATUS_FW_VER_FIELD),
            feature_version: text(&fields, FEATURE_VERSION_FIELD),
            product_id: number(&fields, PID_FIELD, "pid")?,
        },
        activation: Activation {
            secure_element: flag(&fields, SE_ACTIVATED_FIELD),
            ryeex_certificate: flag(&fields, RYEEX_CERT_ACTIVATED_FIELD),
            mi_certificate: flag(&fields, MI_CERT_ACTIVATED_FIELD),
        },
        bound: BindFlags {
            ryeex: flag(&fields, RYEEX_BOUND_FIELD),
            mi: flag(&fields, MI_BOUND_FIELD),
        },
        limits: DeviceLimits {
            pb_max: number(&fields, PB_MAX_FIELD, "pb_max")?,
            device_mtu: number(&fields, DEVICE_MTU_FIELD, "device_mtu")?,
            ble_connection_interval: number(&fields, BLE_CONN_INTERVAL_FIELD, "ble_conn_interval")?,
        },
        accepted_security_suites: numbers(&fields, ACCEPT_SEC_SUITE_FIELD, "accept_sec_suite")?,
        check_status: int32(&fields, CHECK_STATUS_FIELD, "check_status")?,
        has_feature_capability: flag(&fields, HAS_FEATURE_CAP_FIELD),
        upload_data: UploadData {
            days: number(&fields, UPLOAD_DATA_DAYS_FIELD, "upload_data_days")?,
            kind: number(&fields, UPLOAD_DATA_TYPE_FIELD, "upload_data_type")?,
        },
        features: find_all_varints(&support, SUPPORT_FEATURES_FIELD)?
            .into_iter()
            .map(DeviceFeature::from)
            .collect(),
    })
}

/// OPEN, only when the status has `has_feature_capability`; the vendor app ignores a failure.
pub fn get_feature_capability() -> Request {
    Request::open(Cmd::DEV_GET_FEATURE_CAPABILITY)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureType {
    Ota,
    WatchFace,
    Weather,
    Alarm,
    Iot,
    Music,
    Camera,
    Sports,
    Data,
    Other(u64),
}

impl From<u64> for FeatureType {
    fn from(code: u64) -> Self {
        match code {
            0 => FeatureType::Ota,
            1 => FeatureType::WatchFace,
            2 => FeatureType::Weather,
            3 => FeatureType::Alarm,
            4 => FeatureType::Iot,
            5 => FeatureType::Music,
            6 => FeatureType::Camera,
            7 => FeatureType::Sports,
            8 => FeatureType::Data,
            other => FeatureType::Other(other),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureSupport {
    pub feature: FeatureType,
    pub versions: Vec<u32>,
}

pub fn decode_feature_capability(value: &[u8]) -> Result<Vec<FeatureSupport>, Error> {
    let fields = decode_fields(value)?;
    find_all_bytes(&fields, CAPABILITIES_FIELD)
        .into_iter()
        .map(decode_feature_support)
        .collect()
}

fn decode_feature_support(bytes: &[u8]) -> Result<FeatureSupport, Error> {
    let fields = decode_fields(bytes)?;
    Ok(FeatureSupport {
        feature: FeatureType::from(number::<u64>(&fields, CAPABILITY_TYPE_FIELD, "type")?),
        versions: numbers(&fields, CAPABILITY_VERSIONS_FIELD, "support_ver")?,
    })
}

/// OPEN: asks the user to confirm the bind on the watch, which answers with APP_BIND_ACK_RESULT.
pub fn bind_ack_start() -> Request {
    Request::open(Cmd::DEV_BIND_ACK_START)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindAck {
    Confirmed,
    Cancelled,
    Other(i32),
}

/// The value of the APP_BIND_ACK_RESULT request, which the vendor app never answers; it waits 19 s.
pub fn decode_bind_ack_result(value: &[u8]) -> Result<BindAck, Error> {
    let fields = decode_fields(value)?;
    Ok(match int32(&fields, BIND_ACK_CODE_FIELD, "code")? {
        0 => BindAck::Confirmed,
        1 => BindAck::Cancelled,
        other => BindAck::Other(other),
    })
}

/// RC4, after register and after every login.
pub fn get_device_info() -> Request {
    Request::rc4(Cmd::DEV_GET_DEV_INFO)
}

/// The MAC's byte order is not stated, so it stays raw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub did: String,
    pub mac: Vec<u8>,
    pub model: String,
    pub firmware_version: String,
    pub uid: String,
}

pub fn decode_device_info(value: &[u8]) -> Result<DeviceInfo, Error> {
    let fields = decode_fields(value)?;
    Ok(DeviceInfo {
        did: text(&fields, INFO_DID_FIELD),
        mac: bytes(&fields, INFO_MAC_FIELD),
        model: text(&fields, INFO_MODEL_FIELD),
        firmware_version: text(&fields, INFO_FW_VER_FIELD),
        uid: text(&fields, INFO_UID_FIELD),
    })
}

/// RC4, bind only: the signed proof a cloud bind would use; NoiseFit sends it nowhere.
pub fn get_device_credential() -> Request {
    Request::rc4(Cmd::DEV_GET_DEV_CREDENTIAL)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCredential {
    pub sn: i32,
    pub nonce: i32,
    pub did: String,
    pub signature: Vec<u8>,
    pub signature_version: i32,
}

pub fn decode_device_credential(value: &[u8]) -> Result<DeviceCredential, Error> {
    let fields = decode_fields(value)?;
    Ok(DeviceCredential {
        sn: int32(&fields, CREDENTIAL_SN_FIELD, "sn")?,
        nonce: int32(&fields, CREDENTIAL_NONCE_FIELD, "nonce")?,
        did: text(&fields, CREDENTIAL_DID_FIELD),
        signature: bytes(&fields, CREDENTIAL_SIGN_FIELD),
        signature_version: int32(&fields, CREDENTIAL_SIGN_VER_FIELD, "sign_ver")?,
    })
}

/// RC4, ends a bind with error 0 and the status's `ryeex_uid`; sent without waiting for a response.
pub fn bind_succeeded(ryeex_uid: &str) -> Request {
    let uid = if ryeex_uid.is_empty() {
        EMPTY_UID
    } else {
        ryeex_uid
    };
    bind_result(BIND_SUCCEEDED, uid, Channel::Rc4)
}

/// OPEN, ends a stopped or failed bind with error -1.
pub fn bind_failed() -> Request {
    bind_result(BIND_FAILED, EMPTY_UID, Channel::Open)
}

fn bind_result(error: i32, uid: &str, channel: Channel) -> Request {
    let mut body = Vec::new();
    encode_int32_field(BIND_ERROR_FIELD, error, &mut body);
    encode_bytes_field(BIND_UID_FIELD, uid.as_bytes(), &mut body);
    Request {
        cmd: Cmd::DEV_BIND_RESULT,
        channel,
        body,
    }
}

/// RC4, after a bind and after every login.
pub fn set_phone_app_info() -> Request {
    let mut body = Vec::new();
    encode_varint_field(TYPE_FIELD, APP_TYPE, &mut body);
    Request {
        cmd: Cmd::DEV_SET_PHONE_APP_INFO,
        channel: Channel::Rc4,
        body,
    }
}

/// RC4, right after a login.
pub fn get_device_run_state() -> Request {
    Request::rc4(Cmd::DEV_GET_DEV_RUN_STATE)
}

/// The vendor app only logs these; the facts give no meaning for their values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceRunState {
    pub main_state: i32,
    pub sport_id: i32,
    pub track: i32,
}

/// The value of a DEV_GET_DEV_RUN_STATE response or an APP_PUSH_DEV_RUN_STATE request.
pub fn decode_device_run_state(value: &[u8]) -> Result<DeviceRunState, Error> {
    let fields = decode_fields(value)?;
    Ok(DeviceRunState {
        main_state: int32(&fields, RUN_MAIN_STATE_FIELD, "main_state")?,
        sport_id: int32(&fields, RUN_SPORT_ID_FIELD, "sportId")?,
        track: int32(&fields, RUN_TRACK_FIELD, "track")?,
    })
}

/// OPEN: removes the bind; the vendor app forgets the token as soon as it is written.
pub fn unbind() -> Request {
    Request::open(Cmd::DEV_UNBIND)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = concat!(
        "0a02443110011801200028013000388020401e4a05312e302e3552024d315801580262025539680170f7",
        "017a024632800101880107900103980127a2010408010805"
    );

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn request(cmd: Cmd, channel: Channel, body: &str) -> Request {
        Request {
            cmd,
            channel,
            body: hex(body),
        }
    }

    #[test]
    fn asks_for_the_status_as_app_type_1() {
        assert_eq!(
            get_device_status(),
            request(Cmd::DEV_GET_DEV_STATUS, Channel::Open, "0801")
        );
    }

    #[test]
    fn decodes_every_device_status_field() {
        assert_eq!(
            decode_device_status(&hex(STATUS)),
            Ok(DeviceStatus {
                identity: DeviceIdentity {
                    did: "D1".to_string(),
                    mi_did: "M1".to_string(),
                    ryeex_uid: "U9".to_string(),
                    firmware_version: "1.0.5".to_string(),
                    feature_version: "F2".to_string(),
                    product_id: 39,
                },
                activation: Activation {
                    secure_element: true,
                    ryeex_certificate: true,
                    mi_certificate: false,
                },
                bound: BindFlags {
                    ryeex: true,
                    mi: false,
                },
                limits: DeviceLimits {
                    pb_max: 4_096,
                    device_mtu: 247,
                    ble_connection_interval: 30,
                },
                accepted_security_suites: vec![1, 2],
                check_status: 1,
                has_feature_capability: true,
                upload_data: UploadData { days: 7, kind: 3 },
                features: vec![DeviceFeature::WeatherAqi, DeviceFeature::Other(5)],
            })
        );
    }

    #[test]
    fn reads_an_empty_status_as_unbound() {
        assert_eq!(
            decode_device_status(&[]).map(|status| status.bound.ryeex),
            Ok(false)
        );
    }

    #[test]
    fn decodes_the_feature_versions_per_area() {
        assert_eq!(
            decode_feature_capability(&hex("0a060800100110020a0408071003")),
            Ok(vec![
                FeatureSupport {
                    feature: FeatureType::Ota,
                    versions: vec![1, 2],
                },
                FeatureSupport {
                    feature: FeatureType::Sports,
                    versions: vec![3],
                },
            ])
        );
    }

    #[test]
    fn maps_every_documented_feature_type() {
        let types: Vec<FeatureType> = (0..=9).map(FeatureType::from).collect();

        assert_eq!(
            types,
            vec![
                FeatureType::Ota,
                FeatureType::WatchFace,
                FeatureType::Weather,
                FeatureType::Alarm,
                FeatureType::Iot,
                FeatureType::Music,
                FeatureType::Camera,
                FeatureType::Sports,
                FeatureType::Data,
                FeatureType::Other(9)
            ]
        );
    }

    #[test]
    fn reads_a_bind_confirmed_on_the_watch() {
        assert_eq!(decode_bind_ack_result(&hex("0800")), Ok(BindAck::Confirmed));
    }

    #[test]
    fn reads_a_bind_cancelled_on_the_watch() {
        assert_eq!(decode_bind_ack_result(&hex("0801")), Ok(BindAck::Cancelled));
    }

    #[test]
    fn keeps_an_undocumented_bind_ack_code() {
        assert_eq!(decode_bind_ack_result(&hex("0802")), Ok(BindAck::Other(2)));
    }

    #[test]
    fn decodes_the_device_info() {
        assert_eq!(
            decode_device_info(&hex(concat!(
                "0a0244311206c80f101234561a0f636f6c6f726669745f6d69676874792205312e302e352a02",
                "5539"
            ))),
            Ok(DeviceInfo {
                did: "D1".to_string(),
                mac: hex("c80f10123456"),
                model: "colorfit_mighty".to_string(),
                firmware_version: "1.0.5".to_string(),
                uid: "U9".to_string(),
            })
        );
    }

    #[test]
    fn decodes_a_credential_with_a_negative_nonce() {
        assert_eq!(
            decode_device_credential(&hex("080510feffffffffffffffff011a0244312202aabb2801")),
            Ok(DeviceCredential {
                sn: 5,
                nonce: -2,
                did: "D1".to_string(),
                signature: hex("aabb"),
                signature_version: 1,
            })
        );
    }

    #[test]
    fn ends_a_bind_with_error_0_and_the_uid_over_rc4() {
        assert_eq!(
            bind_succeeded("U9"),
            request(Cmd::DEV_BIND_RESULT, Channel::Rc4, "080012025539")
        );
    }

    #[test]
    fn sends_uid_0_when_the_watch_gave_none() {
        assert_eq!(bind_succeeded("").body, hex("0800120130"));
    }

    #[test]
    fn ends_a_failed_bind_with_error_minus_1_over_open() {
        assert_eq!(
            bind_failed(),
            request(
                Cmd::DEV_BIND_RESULT,
                Channel::Open,
                "08ffffffffffffffffff01120130"
            )
        );
    }

    #[test]
    fn sets_phone_app_info_type_1_over_rc4() {
        assert_eq!(
            set_phone_app_info(),
            request(Cmd::DEV_SET_PHONE_APP_INFO, Channel::Rc4, "0801")
        );
    }

    #[test]
    fn decodes_the_run_state() {
        assert_eq!(
            decode_device_run_state(&hex("080210051801")),
            Ok(DeviceRunState {
                main_state: 2,
                sport_id: 5,
                track: 1,
            })
        );
    }

    #[test]
    fn sends_each_bodiless_command_on_its_documented_channel() {
        let routes: Vec<(Cmd, Channel)> = [
            get_feature_capability(),
            bind_ack_start(),
            get_device_info(),
            get_device_credential(),
            get_device_run_state(),
            unbind(),
        ]
        .into_iter()
        .map(|request| (request.cmd, request.channel))
        .collect();

        assert_eq!(
            routes,
            vec![
                (Cmd::DEV_GET_FEATURE_CAPABILITY, Channel::Open),
                (Cmd::DEV_BIND_ACK_START, Channel::Open),
                (Cmd::DEV_GET_DEV_INFO, Channel::Rc4),
                (Cmd::DEV_GET_DEV_CREDENTIAL, Channel::Rc4),
                (Cmd::DEV_GET_DEV_RUN_STATE, Channel::Rc4),
                (Cmd::DEV_UNBIND, Channel::Open)
            ]
        );
    }
}
