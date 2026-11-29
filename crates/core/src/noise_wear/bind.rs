use super::{AppKeyPair, Cmd, Error, PairingKey, Request};
use crate::protobuf::{
    decode_fields, encode_bytes_field, encode_varint_field, find_all_varints, find_bytes,
    find_varint,
};
use crate::ryeex_family::{bytes, int32, number, text};

const DID_FIELD: u32 = 1;
const MODEL_FIELD: u32 = 2;
const VERSION_FIELD: u32 = 3;
const PB_MAX_FIELD: u32 = 4;
const BIND_STATUS_FIELD: u32 = 5;
const UID_FIELD: u32 = 6;
const CHECK_STATUS_FIELD: u32 = 7;
const DEVICE_MTU_FIELD: u32 = 8;
const MAX_HEALTH_COUNT_FIELD: u32 = 9;
const MAX_SPORT_COUNT_FIELD: u32 = 10;
const SUPPORT_DELETE_DATA_FIELD: u32 = 11;
const PID_FIELD: u32 = 12;
const SUPPORT_FEATURE_FIELD: u32 = 13;
const BIND_STATE_FIELD: u32 = 1;
const ACK_TIMEOUT_FIELD: u32 = 2;
const FEATURES_FIELD: u32 = 1;
const KEY_FIELD: u32 = 1;
const TOKEN_VALUE_FIELD: u32 = 1;
const BIND_ACK_RESULT_FIELD: u32 = 1;
const BIND_RESULT_FIELD: u32 = 1;
const BIND_UID_FIELD: u32 = 2;
const RESET_FORCE_FIELD: u32 = 1;
const BIND_SUCCESS: u64 = 1;
const TRUE: u64 = 1;
/// The vendor app sends this fixed uid instead of a real user id.
const VENDOR_APP_UID: &str = "123";
const APP_TOKEN_PROBE: &[u8] = b"G3KENLkUlN3FRD1G";
const DEVICE_TOKEN_PROOF: &[u8] = b"ASERQW4T43FQW3RB";
const DEFAULT_CONFIRMATION_SECONDS: u32 = 20;

/// OPEN, first on every connect.
pub fn get_device_status() -> Request {
    Request::without_body(Cmd::GET_DEVICE_STATUS)
}

/// OPEN: asks the user to approve the bind on the watch.
pub fn request_bind() -> Request {
    Request::without_body(Cmd::REQUEST_BIND)
}

/// OPEN: withdraws a pending bind request; the vendor app ignores the reply.
pub fn cancel_request_bind() -> Request {
    Request::without_body(Cmd::CANCEL_REQUEST_BIND)
}

/// OPEN: the phone's ECDH public key as `X || Y`.
pub fn exchange_public_key(key_pair: &AppKeyPair) -> Request {
    let mut body = Vec::new();
    encode_bytes_field(KEY_FIELD, &key_pair.public_key(), &mut body);
    Request {
        cmd: Cmd::EXCHANGE_PUBLIC_KEY,
        body,
    }
}

/// OPEN, at bind and on every login, though its value is AES-CTR encrypted.
pub fn verify_token(key: &PairingKey) -> Request {
    let mut probe = APP_TOKEN_PROBE.to_vec();
    key.apply(&mut probe);
    let mut body = Vec::new();
    encode_bytes_field(TOKEN_VALUE_FIELD, &probe, &mut body);
    Request {
        cmd: Cmd::VERIFY_TOKEN,
        body,
    }
}

/// AES: completes a bind with SUCCESS and the vendor app's fixed uid.
pub fn bind_result() -> Request {
    let mut body = Vec::new();
    encode_varint_field(BIND_RESULT_FIELD, BIND_SUCCESS, &mut body);
    encode_bytes_field(BIND_UID_FIELD, VENDOR_APP_UID.as_bytes(), &mut body);
    Request {
        cmd: Cmd::BIND_RESULT,
        body,
    }
}

/// AES: factory reset and unbind, forced as the vendor app does.
pub fn reset_device() -> Request {
    let mut body = Vec::new();
    encode_varint_field(RESET_FORCE_FIELD, TRUE, &mut body);
    Request {
        cmd: Cmd::RESET_DEVICE,
        body,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindState {
    /// Connect without a token.
    NotSupported,
    Unbound,
    Bound,
    Other(u64),
}

impl From<u64> for BindState {
    fn from(code: u64) -> Self {
        match code {
            1 => BindState::NotSupported,
            2 => BindState::Unbound,
            3 => BindState::Bound,
            other => BindState::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindStatus {
    pub state: BindState,
    pub ack_timeout_seconds: u32,
}

impl BindStatus {
    /// How long to wait for the on-watch approval: 20 s when the watch gives none.
    pub fn confirmation_timeout_seconds(&self) -> u32 {
        match self.ack_timeout_seconds {
            0 => DEFAULT_CONFIRMATION_SECONDS,
            seconds => seconds,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub did: String,
    pub model: String,
    pub firmware_version: String,
    pub product_id: u32,
    pub uid: u64,
}

/// `device_mtu` sets the BLE chunk size; the vendor app ignores the other limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceLimits {
    pub pb_max: u32,
    pub device_mtu: u32,
    pub max_health_count: u32,
    pub max_sport_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    WeatherAqi,
    Other(u64),
}

impl From<u64> for Feature {
    fn from(code: u64) -> Self {
        match code {
            1 => Feature::WeatherAqi,
            other => Feature::Other(other),
        }
    }
}

/// `check_status` 1 means watch resources are missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceStatus {
    pub identity: DeviceIdentity,
    pub bind: BindStatus,
    pub limits: DeviceLimits,
    pub check_status: i32,
    pub supports_data_deletion: bool,
    pub features: Vec<Feature>,
}

pub fn decode_device_status(value: &[u8]) -> Result<DeviceStatus, Error> {
    let fields = decode_fields(value)?;
    let bind = decode_fields(find_bytes(&fields, BIND_STATUS_FIELD).unwrap_or_default())?;
    let features = decode_fields(find_bytes(&fields, SUPPORT_FEATURE_FIELD).unwrap_or_default())?;
    Ok(DeviceStatus {
        identity: DeviceIdentity {
            did: text(&fields, DID_FIELD),
            model: text(&fields, MODEL_FIELD),
            firmware_version: text(&fields, VERSION_FIELD),
            product_id: number(&fields, PID_FIELD, "pid")?,
            uid: number(&fields, UID_FIELD, "uid")?,
        },
        bind: BindStatus {
            state: BindState::from(find_varint(&bind, BIND_STATE_FIELD).unwrap_or(0)),
            ack_timeout_seconds: number(&bind, ACK_TIMEOUT_FIELD, "ack_timeout")?,
        },
        limits: DeviceLimits {
            pb_max: number(&fields, PB_MAX_FIELD, "pb_max")?,
            device_mtu: number(&fields, DEVICE_MTU_FIELD, "device_mtu")?,
            max_health_count: number(&fields, MAX_HEALTH_COUNT_FIELD, "max_health_count")?,
            max_sport_count: number(&fields, MAX_SPORT_COUNT_FIELD, "max_sport_count")?,
        },
        check_status: int32(&fields, CHECK_STATUS_FIELD, "check_status")?,
        supports_data_deletion: find_varint(&fields, SUPPORT_DELETE_DATA_FIELD) == Some(TRUE),
        features: find_all_varints(&features, FEATURES_FIELD)?
            .into_iter()
            .map(Feature::from)
            .collect(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindDecision {
    Approve,
    /// The vendor app reports "user cancel".
    Cancel,
    Other(u64),
}

impl From<u64> for BindDecision {
    fn from(code: u64) -> Self {
        match code {
            1 => BindDecision::Approve,
            2 => BindDecision::Cancel,
            other => BindDecision::Other(other),
        }
    }
}

pub fn decode_bind_ack(value: &[u8]) -> Result<BindDecision, Error> {
    let fields = decode_fields(value)?;
    Ok(BindDecision::from(
        find_varint(&fields, BIND_ACK_RESULT_FIELD).unwrap_or(0),
    ))
}

/// The watch's `X || Y`, for `AppKeyPair::pairing_key`.
pub fn decode_device_public_key(value: &[u8]) -> Result<Vec<u8>, Error> {
    let fields = decode_fields(value)?;
    find_bytes(&fields, KEY_FIELD)
        .map(<[u8]>::to_vec)
        .ok_or(Error::MissingField { field: "key" })
}

/// The watch proves it holds the same key: its value must decrypt to the fixed proof text.
pub fn check_device_token(value: &[u8], key: &PairingKey) -> Result<(), Error> {
    let fields = decode_fields(value)?;
    let mut proof = bytes(&fields, TOKEN_VALUE_FIELD);
    key.apply(&mut proof);
    if proof == DEVICE_TOKEN_PROOF {
        Ok(())
    } else {
        Err(Error::TokenMismatch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RFC_5903_SHARED_X: &str =
        "d6840f6b42f6edafd13116e0e12565202fef8e9ece7dce03812464d04b9442de";
    const DEVICE_STATUS: &str = concat!(
        "0a02443112084e6f6973654669741a05312e322e33208080012a040803101e3063380140f7014807501e",
        "580160e1216a0408010809"
    );

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn pairing_key() -> PairingKey {
        PairingKey::from_token(&hex(RFC_5903_SHARED_X)).unwrap()
    }

    fn rfc_5903_initiator() -> AppKeyPair {
        let secret = hex("c88f01f510d9ac3f70a292daa2316de544e9aab8afe84049c62a9c57862d1433");
        AppKeyPair::from_secret(&secret.try_into().unwrap()).unwrap()
    }

    #[test]
    fn sends_the_bodiless_bind_commands_with_their_cmd() {
        let cmds: Vec<Cmd> = [get_device_status(), request_bind(), cancel_request_bind()]
            .into_iter()
            .map(|request| request.cmd)
            .collect();

        assert_eq!(
            cmds,
            vec![
                Cmd::GET_DEVICE_STATUS,
                Cmd::REQUEST_BIND,
                Cmd::CANCEL_REQUEST_BIND
            ]
        );
    }

    #[test]
    fn sends_the_public_key_as_x_then_y() {
        assert_eq!(
            exchange_public_key(&rfc_5903_initiator()).body,
            hex(concat!(
                "0a40dad0b65394221cf9b051e1feca5787d098dfe637fc90b9ef945d0c3772581180",
                "5271a0461cdb8252d61f1c456fa3e59ab1f45b33accf5f58389e0577b8990bb3"
            ))
        );
    }

    #[test]
    fn encrypts_the_token_probe() {
        assert_eq!(
            verify_token(&pairing_key()).body,
            hex("0a103d757a7dd597baa8d4aa7e1d3ef71ced")
        );
    }

    #[test]
    fn accepts_the_watch_token_proof() {
        assert_eq!(
            check_device_token(&hex("0a103b15746aca8ce5a98cd70b0a3b807fe8"), &pairing_key()),
            Ok(())
        );
    }

    #[test]
    fn rejects_a_watch_proof_made_with_another_key() {
        assert_eq!(
            check_device_token(&hex("0a103d757a7dd597baa8d4aa7e1d3ef71ced"), &pairing_key()),
            Err(Error::TokenMismatch)
        );
    }

    #[test]
    fn completes_the_bind_with_the_vendor_uid() {
        assert_eq!(
            bind_result(),
            Request {
                cmd: Cmd::BIND_RESULT,
                body: hex("08011203313233"),
            }
        );
    }

    #[test]
    fn forces_the_reset() {
        assert_eq!(
            reset_device(),
            Request {
                cmd: Cmd::RESET_DEVICE,
                body: hex("0801"),
            }
        );
    }

    #[test]
    fn decodes_every_device_status_field() {
        assert_eq!(
            decode_device_status(&hex(DEVICE_STATUS)),
            Ok(DeviceStatus {
                identity: DeviceIdentity {
                    did: "D1".to_string(),
                    model: "NoiseFit".to_string(),
                    firmware_version: "1.2.3".to_string(),
                    product_id: 4321,
                    uid: 99,
                },
                bind: BindStatus {
                    state: BindState::Bound,
                    ack_timeout_seconds: 30,
                },
                limits: DeviceLimits {
                    pb_max: 16_384,
                    device_mtu: 247,
                    max_health_count: 7,
                    max_sport_count: 30,
                },
                check_status: 1,
                supports_data_deletion: true,
                features: vec![Feature::WeatherAqi, Feature::Other(9)],
            })
        );
    }

    #[test]
    fn waits_20_seconds_for_approval_when_the_watch_gives_no_timeout() {
        let status = decode_device_status(&[]).unwrap();

        assert_eq!(status.bind.confirmation_timeout_seconds(), 20);
    }

    #[test]
    fn waits_as_long_as_the_watch_asks_for_approval() {
        let bind = BindStatus {
            state: BindState::Unbound,
            ack_timeout_seconds: 45,
        };

        assert_eq!(bind.confirmation_timeout_seconds(), 45);
    }

    #[test]
    fn maps_every_documented_bind_state() {
        let states: Vec<BindState> = (1..=4).map(BindState::from).collect();

        assert_eq!(
            states,
            vec![
                BindState::NotSupported,
                BindState::Unbound,
                BindState::Bound,
                BindState::Other(4)
            ]
        );
    }

    #[test]
    fn maps_every_documented_bind_decision() {
        let decisions: Vec<Result<BindDecision, Error>> = ["0801", "0802", "0803"]
            .into_iter()
            .map(|value| decode_bind_ack(&hex(value)))
            .collect();

        assert_eq!(
            decisions,
            vec![
                Ok(BindDecision::Approve),
                Ok(BindDecision::Cancel),
                Ok(BindDecision::Other(3))
            ]
        );
    }

    #[test]
    fn reads_the_watch_public_key() {
        assert_eq!(
            decode_device_public_key(&hex("0a03010203")),
            Ok(vec![1, 2, 3])
        );
    }

    #[test]
    fn rejects_a_public_key_reply_without_a_key() {
        assert_eq!(
            decode_device_public_key(&[]),
            Err(Error::MissingField { field: "key" })
        );
    }
}
