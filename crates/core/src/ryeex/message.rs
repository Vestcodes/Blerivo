use super::Error;
use crate::protobuf::{
    Field, decode_fields, encode_bytes_field, encode_int32_field, encode_varint_field, find_bytes,
    find_varint,
};
use crate::ryeex_family::{bytes, int32, narrow, number};

const PROTOCOL_VERSION_FIELD: u32 = 1;
const CMD_FIELD: u32 = 2;
const SESSION_FIELD: u32 = 3;
const REQUEST_FIELD: u32 = 4;
const RESPONSE_FIELD: u32 = 5;
const TOTAL_FIELD: u32 = 1;
const SN_FIELD: u32 = 2;
const REQUEST_VALUE_FIELD: u32 = 3;
const RESPONSE_CODE_FIELD: u32 = 3;
const RESPONSE_VALUE_FIELD: u32 = 4;
const PROTOCOL_VERSION: u64 = 1;
const MIN_PART_LENGTH: usize = 2048;
const FIRST_PART: u64 = 0;
const SINGLE_PART: u64 = 1;
const SUCCESS_CODE: i32 = 0;
const FAILURE_CODE: i32 = -1;

/// An RbpMsg CMD value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cmd(pub u32);

impl Cmd {
    pub const PROP_GET: Cmd = Cmd(0);
    pub const PROP_SET: Cmd = Cmd(1);
    pub const DEV_GET_DEV_STATUS: Cmd = Cmd(5);
    pub const DEV_GET_DEV_INFO: Cmd = Cmd(6);
    pub const DEV_GET_DEV_CREDENTIAL: Cmd = Cmd(7);
    pub const DEV_GET_DEV_RUN_STATE: Cmd = Cmd(9);
    pub const DEV_BIND_ACK_START: Cmd = Cmd(30);
    pub const DEV_BIND_RESULT: Cmd = Cmd(31);
    pub const DEV_UNBIND: Cmd = Cmd(32);
    pub const DEV_SET_PHONE_APP_INFO: Cmd = Cmd(904);
    pub const DEV_SET_TIME_PARAM: Cmd = Cmd(908);
    pub const DEV_GET_FEATURE_CAPABILITY: Cmd = Cmd(971);
    pub const DEV_RESULT_HEALTH_DATA: Cmd = Cmd(974);
    pub const DEV_RESULT_SPORT_DATA: Cmd = Cmd(975);
    pub const DEV_RESULT_BRIEF: Cmd = Cmd(977);
    /// Watch-initiated, without a body: answer with `success_response` only when it came over OPEN.
    pub const APP_UNBIND: Cmd = Cmd(1002);
    /// Watch-initiated and never answered.
    pub const APP_BIND_ACK_RESULT: Cmd = Cmd(1013);
    pub const APP_SPORT_START: Cmd = Cmd(1020);
    pub const APP_SPORT_UPDATE: Cmd = Cmd(1021);
    pub const APP_SPORT_PAUSE: Cmd = Cmd(1022);
    pub const APP_SPORT_RESUME: Cmd = Cmd(1023);
    pub const APP_SPORT_STOP: Cmd = Cmd(1024);
    pub const APP_PUSH_DEV_RUN_STATE: Cmd = Cmd(1052);
    pub const CMD_HEARTBEAT_DATA: Cmd = Cmd(1080);
    pub const APP_UPLOAD_DATA_FINALIZE: Cmd = Cmd(1090);
}

/// Numbers a request, and the response echoes it; the vendor app draws it at random below 1000000.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageSession(pub u32);

/// The characteristic an RbpMsg travels on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// 0xAA01, plaintext: status, feature capability, bind start, unbind and a failed bind result.
    Open,
    /// 0xAA00, sealed with the token: everything else, refused by the watch until login.
    Rc4,
}

/// Body bytes per RbpMsg part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartLength(usize);

impl PartLength {
    pub const BEFORE_DEVICE_STATUS: PartLength = PartLength(MIN_PART_LENGTH);

    /// `max(DeviceStatus.pb_max, 2048)`.
    pub fn for_pb_max(pb_max: u32) -> Self {
        PartLength((pb_max as usize).max(MIN_PART_LENGTH))
    }
}

/// A command, the channel it must take and its serialized body, ready to go out as RbpMsg parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub cmd: Cmd,
    pub channel: Channel,
    pub body: Vec<u8>,
}

impl Request {
    pub(super) fn open(cmd: Cmd) -> Self {
        Request {
            cmd,
            channel: Channel::Open,
            body: Vec::new(),
        }
    }

    pub(super) fn rc4(cmd: Cmd) -> Self {
        Request {
            cmd,
            channel: Channel::Rc4,
            body: Vec::new(),
        }
    }

    /// One RbpMsg per part, each its own transfer; an empty body still writes an empty `val`, which the
    /// facts leave open but nanopb reads like an absent one.
    pub fn parts(&self, session: MessageSession, part_length: PartLength) -> Vec<Vec<u8>> {
        let chunks: Vec<&[u8]> = if self.body.is_empty() {
            vec![&[]]
        } else {
            self.body.chunks(part_length.0).collect()
        };
        let total = chunks.len() as u64;
        chunks
            .iter()
            .zip(FIRST_PART..)
            .map(|(value, sn)| {
                let mut request = part_header(total, sn);
                encode_bytes_field(REQUEST_VALUE_FIELD, value, &mut request);
                envelope(self.cmd, session, REQUEST_FIELD, &request)
            })
            .collect()
    }
}

/// The app's answer to a watch request: same cmd and session, code 0, on the channel it came on.
pub fn success_response(cmd: Cmd, session: MessageSession) -> Vec<u8> {
    let mut response = part_header(SINGLE_PART, FIRST_PART);
    encode_int32_field(RESPONSE_CODE_FIELD, SUCCESS_CODE, &mut response);
    envelope(cmd, session, RESPONSE_FIELD, &response)
}

/// Code 0 with the reply message the command returns.
pub fn value_response(cmd: Cmd, session: MessageSession, value: &[u8]) -> Vec<u8> {
    let mut response = part_header(SINGLE_PART, FIRST_PART);
    encode_int32_field(RESPONSE_CODE_FIELD, SUCCESS_CODE, &mut response);
    encode_bytes_field(RESPONSE_VALUE_FIELD, value, &mut response);
    envelope(cmd, session, RESPONSE_FIELD, &response)
}

/// Code -1, the app's only failure answer.
pub fn failure_response(cmd: Cmd, session: MessageSession) -> Vec<u8> {
    let mut response = part_header(SINGLE_PART, FIRST_PART);
    encode_int32_field(RESPONSE_CODE_FIELD, FAILURE_CODE, &mut response);
    envelope(cmd, session, RESPONSE_FIELD, &response)
}

fn part_header(total: u64, sn: u64) -> Vec<u8> {
    let mut header = Vec::new();
    encode_varint_field(TOTAL_FIELD, total, &mut header);
    encode_varint_field(SN_FIELD, sn, &mut header);
    header
}

fn envelope(cmd: Cmd, session: MessageSession, direction: u32, part: &[u8]) -> Vec<u8> {
    let mut message = Vec::new();
    encode_varint_field(PROTOCOL_VERSION_FIELD, PROTOCOL_VERSION, &mut message);
    encode_varint_field(CMD_FIELD, u64::from(cmd.0), &mut message);
    encode_varint_field(SESSION_FIELD, u64::from(session.0), &mut message);
    encode_bytes_field(direction, part, &mut message);
    message
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseCode {
    Success,
    LowPower,
    DecodeFailed,
    NotFound,
    InvalidParam,
    NoMemory,
    ExecutionFailed,
    TableFull,
    EncodeFailed,
    SignVerifyFailed,
    NotBound,
    AlreadyExists,
    InvalidState,
    InvalidStateRunning,
    InvalidStateOta,
    InvalidStateCard,
    InvalidStateUploadData,
    Busy,
    /// The app's answer to a watch request it could not serve.
    Failure,
    Other(i32),
}

impl From<i32> for ResponseCode {
    fn from(code: i32) -> Self {
        match code {
            0 => ResponseCode::Success,
            1 => ResponseCode::LowPower,
            2 => ResponseCode::DecodeFailed,
            3 => ResponseCode::NotFound,
            4 => ResponseCode::InvalidParam,
            5 => ResponseCode::NoMemory,
            6 => ResponseCode::ExecutionFailed,
            7 => ResponseCode::TableFull,
            8 => ResponseCode::EncodeFailed,
            9 => ResponseCode::SignVerifyFailed,
            10 => ResponseCode::NotBound,
            11 => ResponseCode::AlreadyExists,
            12 => ResponseCode::InvalidState,
            13 => ResponseCode::InvalidStateRunning,
            14 => ResponseCode::InvalidStateOta,
            15 => ResponseCode::InvalidStateCard,
            16 => ResponseCode::InvalidStateUploadData,
            17 => ResponseCode::Busy,
            -1 => ResponseCode::Failure,
            other => ResponseCode::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    /// Sent by the watch on its own: heartbeats, sport events, unbind, bind acks.
    Request,
    Response(ResponseCode),
}

/// One decoded RbpMsg part; `value` is the serialized command message it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub kind: MessageKind,
    pub cmd: Cmd,
    pub session: MessageSession,
    pub total: u32,
    pub sn: u32,
    pub value: Vec<u8>,
}

impl Message {
    /// The value of a code-0 response to `cmd` in `session`; the vendor app drops other sessions.
    pub fn response_value(&self, cmd: Cmd, session: MessageSession) -> Result<&[u8], Error> {
        let MessageKind::Response(code) = self.kind else {
            return Err(Error::UnexpectedRequest { cmd: self.cmd.0 });
        };
        if self.cmd != cmd {
            return Err(Error::UnexpectedCmd {
                expected: cmd.0,
                actual: self.cmd.0,
            });
        }
        if self.session != session {
            return Err(Error::SessionMismatch {
                expected: session.0,
                actual: self.session.0,
            });
        }
        match code {
            ResponseCode::Success => Ok(&self.value),
            code => Err(Error::Rejected { code }),
        }
    }
}

/// An absent response code reads as 0, success, as proto2 defaults it.
pub fn decode_message(rbp_msg: &[u8]) -> Result<Message, Error> {
    let fields = decode_fields(rbp_msg)?;
    let cmd = find_varint(&fields, CMD_FIELD).ok_or(Error::MissingField { field: "cmd" })?;
    let (kind, part) = message_part(&fields)?;
    Ok(Message {
        kind,
        cmd: Cmd(narrow(cmd, "cmd")?),
        session: MessageSession(number(&fields, SESSION_FIELD, "session_id")?),
        total: number(&part, TOTAL_FIELD, "total")?,
        sn: number(&part, SN_FIELD, "sn")?,
        value: bytes(&part, value_field(kind)),
    })
}

fn message_part<'a>(fields: &[Field<'a>]) -> Result<(MessageKind, Vec<Field<'a>>), Error> {
    if let Some(request) = find_bytes(fields, REQUEST_FIELD) {
        return Ok((MessageKind::Request, decode_fields(request)?));
    }
    let response = find_bytes(fields, RESPONSE_FIELD).ok_or(Error::MissingField {
        field: "req or res",
    })?;
    let part = decode_fields(response)?;
    let code = int32(&part, RESPONSE_CODE_FIELD, "res.code")?;
    Ok((MessageKind::Response(ResponseCode::from(code)), part))
}

fn value_field(kind: MessageKind) -> u32 {
    match kind {
        MessageKind::Request => REQUEST_VALUE_FIELD,
        MessageKind::Response(_) => RESPONSE_VALUE_FIELD,
    }
}

/// Joins the values of a multi-part message in `sn` order.
pub fn join_parts(parts: &[Message]) -> Result<Vec<u8>, Error> {
    let total = parts.first().map_or(0, |part| part.total);
    (0..total)
        .map(|sn| {
            parts
                .iter()
                .find(|part| part.sn == sn)
                .map(|part| part.value.as_slice())
                .ok_or(Error::MissingPart { sn, total })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|values| values.concat())
}

/// A proto2 `bool`: any non-zero varint is true, an absent one false.
pub(super) fn flag(fields: &[Field<'_>], field_number: u32) -> bool {
    find_varint(fields, field_number).is_some_and(|value| value != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: MessageSession = MessageSession(123_456);

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn part(sn: u32, value: &[u8]) -> Message {
        Message {
            kind: MessageKind::Response(ResponseCode::Success),
            cmd: Cmd::DEV_RESULT_HEALTH_DATA,
            session: SESSION,
            total: 2,
            sn,
            value: value.to_vec(),
        }
    }

    fn decoded(text: &str) -> Message {
        decode_message(&hex(text)).unwrap()
    }

    #[test]
    fn wraps_a_body_in_one_versioned_request_part() {
        let request = Request {
            cmd: Cmd::DEV_GET_DEV_STATUS,
            channel: Channel::Open,
            body: hex("0801"),
        };

        assert_eq!(
            request.parts(SESSION, PartLength::BEFORE_DEVICE_STATUS),
            vec![hex("0801100518c0c4072208080110001a020801")]
        );
    }

    #[test]
    fn sends_a_bodiless_request_with_an_empty_value() {
        let request = Request::rc4(Cmd::DEV_RESULT_BRIEF);

        assert_eq!(
            request.parts(SESSION, PartLength::BEFORE_DEVICE_STATUS),
            vec![hex("080110d10718c0c4072206080110001a00")]
        );
    }

    #[test]
    fn cuts_a_long_body_into_numbered_parts() {
        let request = Request {
            cmd: Cmd::PROP_SET,
            channel: Channel::Rc4,
            body: vec![0xAA; 4_097],
        };
        let parts: Vec<(u32, u32, usize)> = request
            .parts(SESSION, PartLength::for_pb_max(4_096))
            .iter()
            .map(|part| decode_message(part).unwrap())
            .map(|part| (part.total, part.sn, part.value.len()))
            .collect();

        assert_eq!(parts, vec![(2, 0, 4_096), (2, 1, 1)]);
    }

    #[test]
    fn never_cuts_parts_below_2048_bytes() {
        assert_eq!(PartLength::for_pb_max(512), PartLength(2_048));
    }

    #[test]
    fn answers_a_watch_request_with_code_0() {
        assert_eq!(
            success_response(Cmd::CMD_HEARTBEAT_DATA, SESSION),
            hex("080110b80818c0c4072a06080110001800")
        );
    }

    #[test]
    fn answers_with_a_value_and_code_0() {
        assert_eq!(
            value_response(Cmd::APP_SPORT_UPDATE, SESSION, &[0xAA]),
            hex("080110fd0718c0c4072a090801100018002201aa")
        );
    }

    #[test]
    fn fails_a_watch_request_with_code_minus_1() {
        assert_eq!(
            failure_response(Cmd::CMD_HEARTBEAT_DATA, SESSION),
            hex("080110b80818c0c4072a0f0801100018ffffffffffffffffff01")
        );
    }

    #[test]
    fn decodes_a_watch_request() {
        assert_eq!(
            decode_message(&hex("080110b80818c0c4072208080110001a021055")),
            Ok(Message {
                kind: MessageKind::Request,
                cmd: Cmd::CMD_HEARTBEAT_DATA,
                session: SESSION,
                total: 1,
                sn: 0,
                value: hex("1055"),
            })
        );
    }

    #[test]
    fn reads_the_value_of_a_successful_response() {
        let message = decoded("0801100518c0c4072a090801100018002201aa");

        assert_eq!(
            message.response_value(Cmd::DEV_GET_DEV_STATUS, SESSION),
            Ok(&[0xAA][..])
        );
    }

    #[test]
    fn reads_a_response_without_a_code_as_success() {
        let message = decoded("0801100518c0c4072a07080110002201aa");

        assert_eq!(message.kind, MessageKind::Response(ResponseCode::Success));
    }

    #[test]
    fn reports_the_code_of_a_rejected_response() {
        let message = decoded("0801100518c0c4072a0608011000180a");

        assert_eq!(
            message.response_value(Cmd::DEV_GET_DEV_STATUS, SESSION),
            Err(Error::Rejected {
                code: ResponseCode::NotBound
            })
        );
    }

    #[test]
    fn reads_a_negative_response_code() {
        let message = decoded("0801100518c0c4072a0f0801100018ffffffffffffffffff01");

        assert_eq!(message.kind, MessageKind::Response(ResponseCode::Failure));
    }

    #[test]
    fn refuses_a_response_from_another_session() {
        let message = decoded("0801100518c0c4072a090801100018002201aa");

        assert_eq!(
            message.response_value(Cmd::DEV_GET_DEV_STATUS, MessageSession(1)),
            Err(Error::SessionMismatch {
                expected: 1,
                actual: 123_456
            })
        );
    }

    #[test]
    fn refuses_a_response_to_another_command() {
        let message = decoded("0801100518c0c4072a090801100018002201aa");

        assert_eq!(
            message.response_value(Cmd::DEV_GET_DEV_INFO, SESSION),
            Err(Error::UnexpectedCmd {
                expected: 6,
                actual: 5
            })
        );
    }

    #[test]
    fn refuses_a_watch_request_as_a_response() {
        let message = decoded("080110b80818c0c4072208080110001a021055");

        assert_eq!(
            message.response_value(Cmd::CMD_HEARTBEAT_DATA, SESSION),
            Err(Error::UnexpectedRequest { cmd: 1_080 })
        );
    }

    #[test]
    fn rejects_an_rbp_msg_without_a_cmd() {
        assert_eq!(
            decode_message(&hex("08012200")),
            Err(Error::MissingField { field: "cmd" })
        );
    }

    #[test]
    fn rejects_an_rbp_msg_with_neither_req_nor_res() {
        assert_eq!(
            decode_message(&hex("08011005")),
            Err(Error::MissingField {
                field: "req or res"
            })
        );
    }

    #[test]
    fn reports_a_malformed_rbp_msg() {
        assert_eq!(
            decode_message(&[0x22, 0x05]),
            Err(Error::Protobuf(crate::protobuf::Error::Truncated))
        );
    }

    #[test]
    fn joins_parts_in_sn_order() {
        assert_eq!(
            join_parts(&[part(1, b"cd"), part(0, b"ab")]),
            Ok(b"abcd".to_vec())
        );
    }

    #[test]
    fn rejects_a_join_with_a_part_missing() {
        assert_eq!(
            join_parts(&[part(1, b"cd")]),
            Err(Error::MissingPart { sn: 0, total: 2 })
        );
    }

    #[test]
    fn maps_every_documented_response_code() {
        let codes: Vec<ResponseCode> = (-1..=18).map(ResponseCode::from).collect();

        assert_eq!(
            codes,
            vec![
                ResponseCode::Failure,
                ResponseCode::Success,
                ResponseCode::LowPower,
                ResponseCode::DecodeFailed,
                ResponseCode::NotFound,
                ResponseCode::InvalidParam,
                ResponseCode::NoMemory,
                ResponseCode::ExecutionFailed,
                ResponseCode::TableFull,
                ResponseCode::EncodeFailed,
                ResponseCode::SignVerifyFailed,
                ResponseCode::NotBound,
                ResponseCode::AlreadyExists,
                ResponseCode::InvalidState,
                ResponseCode::InvalidStateRunning,
                ResponseCode::InvalidStateOta,
                ResponseCode::InvalidStateCard,
                ResponseCode::InvalidStateUploadData,
                ResponseCode::Busy,
                ResponseCode::Other(18)
            ]
        );
    }

    #[test]
    fn reads_any_non_zero_varint_as_true() {
        let bytes = hex("2802");
        let fields = decode_fields(&bytes).unwrap();

        assert!(flag(&fields, 5));
    }
}
