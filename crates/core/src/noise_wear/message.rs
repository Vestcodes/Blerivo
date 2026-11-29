use super::Error;
use crate::protobuf::{
    Field, decode_fields, encode_bytes_field, encode_varint_field, find_all_varints, find_bytes,
    find_varint,
};

const REQUEST_FIELD: u32 = 8;
const RESPONSE_FIELD: u32 = 9;
const CMD_FIELD: u32 = 1;
const SESSION_FIELD: u32 = 2;
const TOTAL_FIELD: u32 = 3;
const SN_FIELD: u32 = 4;
const BODY_FIELD: u32 = 5;
const REQUEST_VALUE_FIELD: u32 = 1;
const RESPONSE_CODE_FIELD: u32 = 1;
const RESPONSE_VALUE_FIELD: u32 = 2;
const MAX_PART_LENGTH: usize = 16_384;
const SINGLE_PART: u64 = 1;
const FIRST_PART: u64 = 0;

/// An NPBCommand.Cmd value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cmd(pub u32);

impl Cmd {
    pub const PROP_GET: Cmd = Cmd(0);
    pub const PROP_SET: Cmd = Cmd(1);
    pub const PROP_PUBLISH: Cmd = Cmd(4);
    pub const GET_DEVICE_STATUS: Cmd = Cmd(100);
    pub const REQUEST_BIND: Cmd = Cmd(101);
    pub const CANCEL_REQUEST_BIND: Cmd = Cmd(102);
    pub const EXCHANGE_PUBLIC_KEY: Cmd = Cmd(103);
    pub const VERIFY_TOKEN: Cmd = Cmd(104);
    pub const BIND_RESULT: Cmd = Cmd(105);
    pub const RESET_DEVICE: Cmd = Cmd(106);
    pub const SYNC_RUNTIME: Cmd = Cmd(200);
    pub const SET_CLOCK_TIME: Cmd = Cmd(202);
    pub const FETCH_FITNESS_BRIEF: Cmd = Cmd(300);
    pub const FETCH_HEALTH_DATA: Cmd = Cmd(301);
    pub const FETCH_SPORT_DATA: Cmd = Cmd(302);
    pub const DELETE_FITNESS_DATA: Cmd = Cmd(303);
    pub const MONITOR_HEALTH_ACTIVITIES: Cmd = Cmd(304);
    pub const MONITOR_SPORT_RECORD: Cmd = Cmd(305);
}

/// Numbers a request, and the response echoes it; draw it at random from 255 to 65535.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageSession(pub u16);

/// A command and its serialized body, ready to go out as Msg parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub cmd: Cmd,
    pub body: Vec<u8>,
}

impl Request {
    pub(super) fn without_body(cmd: Cmd) -> Self {
        Request {
            cmd,
            body: Vec::new(),
        }
    }

    /// One Msg per 16384 body bytes, each its own transfer; an empty body still sends an empty `body.val`.
    pub fn parts(&self, session: MessageSession) -> Vec<Vec<u8>> {
        let chunks: Vec<&[u8]> = if self.body.is_empty() {
            vec![&[]]
        } else {
            self.body.chunks(MAX_PART_LENGTH).collect()
        };
        let total = chunks.len() as u64;
        chunks
            .iter()
            .zip(FIRST_PART..)
            .map(|(value, sn)| {
                let mut body = Vec::new();
                encode_bytes_field(REQUEST_VALUE_FIELD, value, &mut body);
                envelope(REQUEST_FIELD, self.cmd, session, (total, sn), &body)
            })
            .collect()
    }
}

/// The app's answer to a watch request (property publish, monitor pushes): same cmd and session, SUCCESS.
pub fn success_response(cmd: Cmd, session: MessageSession) -> Vec<u8> {
    let mut body = Vec::new();
    encode_varint_field(RESPONSE_CODE_FIELD, ResponseCode::SUCCESS, &mut body);
    envelope(
        RESPONSE_FIELD,
        cmd,
        session,
        (SINGLE_PART, FIRST_PART),
        &body,
    )
}

fn envelope(
    direction: u32,
    cmd: Cmd,
    session: MessageSession,
    (total, sn): (u64, u64),
    body: &[u8],
) -> Vec<u8> {
    let mut inner = Vec::new();
    encode_varint_field(CMD_FIELD, u64::from(cmd.0), &mut inner);
    encode_varint_field(SESSION_FIELD, u64::from(session.0), &mut inner);
    encode_varint_field(TOTAL_FIELD, total, &mut inner);
    encode_varint_field(SN_FIELD, sn, &mut inner);
    encode_bytes_field(BODY_FIELD, body, &mut inner);
    let mut message = Vec::new();
    encode_bytes_field(direction, &inner, &mut message);
    message
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseCode {
    Success,
    LowPower,
    NotFound,
    InvalidParam,
    NoMemory,
    ExecutionFailed,
    DecodeFailed,
    EncodeFailed,
    NotBound,
    AlreadyExists,
    InvalidState,
    Busy,
    Other(u64),
}

impl ResponseCode {
    const SUCCESS: u64 = 1;
}

impl From<u64> for ResponseCode {
    fn from(code: u64) -> Self {
        match code {
            1 => ResponseCode::Success,
            2 => ResponseCode::LowPower,
            3 => ResponseCode::NotFound,
            4 => ResponseCode::InvalidParam,
            5 => ResponseCode::NoMemory,
            6 => ResponseCode::ExecutionFailed,
            7 => ResponseCode::DecodeFailed,
            8 => ResponseCode::EncodeFailed,
            10 => ResponseCode::NotBound,
            11 => ResponseCode::AlreadyExists,
            12 => ResponseCode::InvalidState,
            13 => ResponseCode::Busy,
            other => ResponseCode::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    /// Sent by the watch on its own: property publishes and monitor pushes.
    Request,
    Response(ResponseCode),
}

/// One decoded Msg part; `value` is the serialized command message inside its body.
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
    /// The value of a SUCCESS response to `cmd` in `session`; the vendor SDK drops other sessions.
    pub fn response_value(&self, cmd: Cmd, session: MessageSession) -> Result<&[u8], Error> {
        let MessageKind::Response(code) = self.kind else {
            return Err(Error::UnexpectedRequest { cmd: self.cmd.0 });
        };
        expect_cmd(cmd, self.cmd)?;
        expect_message_session(session, self.session)?;
        match code {
            ResponseCode::Success => Ok(&self.value),
            code => Err(Error::Rejected { code }),
        }
    }
}

pub fn decode_message(bytes: &[u8]) -> Result<Message, Error> {
    let fields = decode_fields(bytes)?;
    if let Some(request) = find_bytes(&fields, REQUEST_FIELD) {
        return decode_envelope(request, request_body);
    }
    let response = find_bytes(&fields, RESPONSE_FIELD).ok_or(Error::MissingField {
        field: "request or response",
    })?;
    decode_envelope(response, response_body)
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

type BodyReader = fn(&[Field<'_>]) -> Result<(MessageKind, Vec<u8>), Error>;

fn decode_envelope(bytes: &[u8], read_body: BodyReader) -> Result<Message, Error> {
    let fields = decode_fields(bytes)?;
    let cmd = find_varint(&fields, CMD_FIELD).ok_or(Error::MissingField { field: "cmd" })?;
    let body = decode_fields(find_bytes(&fields, BODY_FIELD).unwrap_or_default())?;
    let (kind, value) = read_body(&body)?;
    Ok(Message {
        kind,
        cmd: Cmd(narrow(cmd, "cmd")?),
        session: MessageSession(number(&fields, SESSION_FIELD, "session_id")?),
        total: number(&fields, TOTAL_FIELD, "total")?,
        sn: number(&fields, SN_FIELD, "sn")?,
        value,
    })
}

fn request_body(body: &[Field<'_>]) -> Result<(MessageKind, Vec<u8>), Error> {
    Ok((MessageKind::Request, bytes(body, REQUEST_VALUE_FIELD)))
}

fn response_body(body: &[Field<'_>]) -> Result<(MessageKind, Vec<u8>), Error> {
    let code = find_varint(body, RESPONSE_CODE_FIELD).ok_or(Error::MissingField {
        field: "response.body.code",
    })?;
    Ok((
        MessageKind::Response(ResponseCode::from(code)),
        bytes(body, RESPONSE_VALUE_FIELD),
    ))
}

fn expect_cmd(expected: Cmd, actual: Cmd) -> Result<(), Error> {
    if expected == actual {
        Ok(())
    } else {
        Err(Error::UnexpectedCmd {
            expected: expected.0,
            actual: actual.0,
        })
    }
}

fn expect_message_session(expected: MessageSession, actual: MessageSession) -> Result<(), Error> {
    if expected == actual {
        Ok(())
    } else {
        Err(Error::SessionMismatch {
            expected: expected.0,
            actual: actual.0,
        })
    }
}

/// An unsigned field, absent meaning zero, narrowed to the type the facts give it.
pub(super) fn number<T: TryFrom<u64>>(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<T, Error> {
    narrow(find_varint(fields, field_number).unwrap_or(0), name)
}

/// A repeated unsigned field, packed or not, each value narrowed to `u32`.
pub(super) fn numbers(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<Vec<u32>, Error> {
    find_all_varints(fields, field_number)?
        .into_iter()
        .map(|value| narrow(value, name))
        .collect()
}

/// An `int32`, which protobuf sign-extends to ten bytes when negative.
pub(super) fn int32(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<i32, Error> {
    let value = find_varint(fields, field_number).unwrap_or(0);
    i32::try_from(value as i64).map_err(|_| Error::ValueOutOfRange { field: name, value })
}

pub(super) fn text(fields: &[Field<'_>], field_number: u32) -> String {
    String::from_utf8_lossy(find_bytes(fields, field_number).unwrap_or_default()).into_owned()
}

pub(super) fn bytes(fields: &[Field<'_>], field_number: u32) -> Vec<u8> {
    find_bytes(fields, field_number)
        .unwrap_or_default()
        .to_vec()
}

fn narrow<T: TryFrom<u64>>(value: u64, name: &'static str) -> Result<T, Error> {
    T::try_from(value).map_err(|_| Error::ValueOutOfRange { field: name, value })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: MessageSession = MessageSession(0x1234);

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn part(sn: u32, value: &[u8]) -> Message {
        Message {
            kind: MessageKind::Response(ResponseCode::Success),
            cmd: Cmd::FETCH_HEALTH_DATA,
            session: SESSION,
            total: 2,
            sn,
            value: value.to_vec(),
        }
    }

    #[test]
    fn wraps_a_bodiless_request_in_one_part_with_an_empty_value() {
        let request = Request::without_body(Cmd::GET_DEVICE_STATUS);

        assert_eq!(
            request.parts(SESSION),
            vec![hex("420d086410b424180120002a020a00")]
        );
    }

    #[test]
    fn cuts_a_long_body_into_numbered_16384_byte_parts() {
        let request = Request {
            cmd: Cmd::PROP_SET,
            body: vec![0xAA; 16_385],
        };
        let parts: Vec<Message> = request
            .parts(SESSION)
            .iter()
            .map(|part| decode_message(part).unwrap())
            .collect();

        assert_eq!(
            parts
                .iter()
                .map(|part| (part.total, part.sn, part.value.len()))
                .collect::<Vec<_>>(),
            vec![(2, 0, 16_384), (2, 1, 1)]
        );
    }

    #[test]
    fn answers_a_watch_request_with_success() {
        assert_eq!(
            success_response(Cmd::PROP_PUBLISH, SESSION),
            hex("4a0d080410b424180120002a020801")
        );
    }

    #[test]
    fn decodes_a_watch_request() {
        let bytes = Request {
            cmd: Cmd::PROP_PUBLISH,
            body: vec![0x08, 0x01],
        }
        .parts(SESSION)
        .remove(0);

        assert_eq!(
            decode_message(&bytes),
            Ok(Message {
                kind: MessageKind::Request,
                cmd: Cmd::PROP_PUBLISH,
                session: SESSION,
                total: 1,
                sn: 0,
                value: vec![0x08, 0x01],
            })
        );
    }

    #[test]
    fn reads_the_value_of_a_successful_response() {
        let message = decode_message(&hex("4a10086410b424180120002a0508011201aa")).unwrap();

        assert_eq!(
            message.response_value(Cmd::GET_DEVICE_STATUS, SESSION),
            Ok(&[0xAA][..])
        );
    }

    #[test]
    fn reports_the_code_of_a_rejected_response() {
        let message = decode_message(&hex("4a0d086410b424180120002a02080a")).unwrap();

        assert_eq!(
            message.response_value(Cmd::GET_DEVICE_STATUS, SESSION),
            Err(Error::Rejected {
                code: ResponseCode::NotBound
            })
        );
    }

    #[test]
    fn refuses_a_response_from_another_session() {
        let message = decode_message(&hex("4a0d086410b424180120002a020801")).unwrap();

        assert_eq!(
            message.response_value(Cmd::GET_DEVICE_STATUS, MessageSession(0x4321)),
            Err(Error::SessionMismatch {
                expected: 0x4321,
                actual: 0x1234
            })
        );
    }

    #[test]
    fn refuses_a_response_to_another_command() {
        let message = decode_message(&hex("4a0d086410b424180120002a020801")).unwrap();

        assert_eq!(
            message.response_value(Cmd::REQUEST_BIND, SESSION),
            Err(Error::UnexpectedCmd {
                expected: 101,
                actual: 100
            })
        );
    }

    #[test]
    fn refuses_a_watch_request_as_a_response() {
        let message = decode_message(&hex("420d080410b424180120002a020a00")).unwrap();

        assert_eq!(
            message.response_value(Cmd::PROP_PUBLISH, SESSION),
            Err(Error::UnexpectedRequest { cmd: 4 })
        );
    }

    #[test]
    fn rejects_a_msg_with_neither_request_nor_response() {
        assert_eq!(
            decode_message(&[]),
            Err(Error::MissingField {
                field: "request or response"
            })
        );
    }

    #[test]
    fn rejects_a_response_without_a_code() {
        assert_eq!(
            decode_message(&hex("4a0b086410b424180120002a00")),
            Err(Error::MissingField {
                field: "response.body.code"
            })
        );
    }

    #[test]
    fn rejects_an_envelope_without_a_cmd() {
        assert_eq!(
            decode_message(&hex("42022a00")),
            Err(Error::MissingField { field: "cmd" })
        );
    }

    #[test]
    fn rejects_a_session_wider_than_16_bits() {
        assert_eq!(
            decode_message(&hex("420c086410808004180120002a00")).map(|_| ()),
            Err(Error::ValueOutOfRange {
                field: "session_id",
                value: 65_536
            })
        );
    }

    #[test]
    fn reports_a_malformed_msg() {
        assert_eq!(
            decode_message(&[0x42, 0x05]),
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
    fn reads_a_negative_int32() {
        let bytes = hex("38ffffffffffffffffff01");
        let fields = decode_fields(&bytes).unwrap();

        assert_eq!(int32(&fields, 7, "check_status"), Ok(-1));
    }

    #[test]
    fn rejects_an_int32_beyond_32_bits() {
        let bytes = hex("388080808010");
        let fields = decode_fields(&bytes).unwrap();

        assert_eq!(
            int32(&fields, 7, "check_status"),
            Err(Error::ValueOutOfRange {
                field: "check_status",
                value: 4_294_967_296
            })
        );
    }

    #[test]
    fn maps_every_documented_response_code() {
        let codes: Vec<ResponseCode> = (1..=14).map(ResponseCode::from).collect();

        assert_eq!(
            codes,
            vec![
                ResponseCode::Success,
                ResponseCode::LowPower,
                ResponseCode::NotFound,
                ResponseCode::InvalidParam,
                ResponseCode::NoMemory,
                ResponseCode::ExecutionFailed,
                ResponseCode::DecodeFailed,
                ResponseCode::EncodeFailed,
                ResponseCode::Other(9),
                ResponseCode::NotBound,
                ResponseCode::AlreadyExists,
                ResponseCode::InvalidState,
                ResponseCode::Busy,
                ResponseCode::Other(14)
            ]
        );
    }
}
