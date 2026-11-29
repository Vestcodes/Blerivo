use super::Error;

const D2D: u8 = 0x01;
const PHONE: u8 = 0x00;
const WATCH: u8 = 0x01;
const REQUEST_WANTING_RESPONSE: u8 = 0x10;
const RESPONSE: u8 = 0x40;
const TYPE_SHIFT: u32 = 6;
const SERVICE_VERSION: u8 = 0x01;
const NAME_END: u8 = 0x00;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketKind {
    Request,
    Response,
    Ack,
    Other(u8),
}

impl From<u8> for PacketKind {
    fn from(info: u8) -> Self {
        match info >> TYPE_SHIFT {
            0 => PacketKind::Request,
            1 => PacketKind::Response,
            2 => PacketKind::Ack,
            other => PacketKind::Other(other),
        }
    }
}

/// A D2D packet; a response's `body` is the raw service output, empty when the service was not found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub kind: PacketKind,
    pub source: u8,
    pub destination: u8,
    pub packet_id: u8,
    pub body: Vec<u8>,
}

/// A uRPC call the watch makes to a phone service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceCall {
    pub service: Vec<u8>,
    pub version: u8,
    pub input: Vec<u8>,
}

/// A phone request to a watch service: `01 00 01 [packet id] 10 [service] 00 01 [input]`.
pub fn encode_request(packet_id: u8, service: &str, input: &[u8]) -> Vec<u8> {
    let mut packet = vec![D2D, PHONE, WATCH, packet_id, REQUEST_WANTING_RESPONSE];
    packet.extend_from_slice(service.as_bytes());
    packet.extend_from_slice(&[NAME_END, SERVICE_VERSION]);
    packet.extend_from_slice(input);
    packet
}

/// The phone's answer to a watch call, repeating its packet id.
pub fn encode_response(packet_id: u8, output: &[u8]) -> Vec<u8> {
    let mut packet = vec![D2D, PHONE, WATCH, packet_id, RESPONSE];
    packet.extend_from_slice(output);
    packet
}

pub fn decode_packet(payload: &[u8]) -> Result<Packet, Error> {
    let [proto, source, destination, packet_id, info, body @ ..] = payload else {
        return Err(Error::PacketTooShort {
            length: payload.len(),
        });
    };
    if *proto != D2D {
        return Err(Error::UnsupportedTransport { proto: *proto });
    }
    Ok(Packet {
        kind: PacketKind::from(*info),
        source: *source,
        destination: *destination,
        packet_id: *packet_id,
        body: body.to_vec(),
    })
}

pub fn decode_service_call(body: &[u8]) -> Result<ServiceCall, Error> {
    let name_end = body
        .iter()
        .position(|byte| *byte == NAME_END)
        .ok_or(Error::MissingServiceName)?;
    let [version, input @ ..] = &body[name_end + 1..] else {
        return Err(Error::MissingServiceName);
    };
    Ok(ServiceCall {
        service: body[..name_end].to_vec(),
        version: *version,
        input: input.to_vec(),
    })
}

/// A service reply the phone does not read; an empty one means the watch lacks the service.
pub(super) fn require_service_output(output: &[u8]) -> Result<(), Error> {
    if output.is_empty() {
        Err(Error::ServiceNotFound)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_a_service_request_to_the_watch() {
        assert_eq!(
            encode_request(0x00, "ffi", &[0x81, 0x08, 0x00]),
            vec![
                0x01, 0x00, 0x01, 0x00, 0x10, 0x66, 0x66, 0x69, 0x00, 0x01, 0x81, 0x08, 0x00
            ]
        );
    }

    #[test]
    fn answers_a_watch_call_with_its_packet_id() {
        assert_eq!(
            encode_response(0x22, &[0xCD]),
            vec![0x01, 0x00, 0x01, 0x22, 0x40, 0xCD]
        );
    }

    #[test]
    fn decodes_the_documented_watch_response() {
        assert_eq!(
            decode_packet(&[0x01, 0x01, 0x00, 0x07, 0x40, 0x04, 0x00, 0x00, 0x00, 0x00]),
            Ok(Packet {
                kind: PacketKind::Response,
                source: 0x01,
                destination: 0x00,
                packet_id: 0x07,
                body: vec![0x04, 0x00, 0x00, 0x00, 0x00]
            })
        );
    }

    #[test]
    fn maps_every_packet_type() {
        let kinds = [0x10, 0x40, 0x80, 0xC0].map(PacketKind::from);

        assert_eq!(
            kinds,
            [
                PacketKind::Request,
                PacketKind::Response,
                PacketKind::Ack,
                PacketKind::Other(3)
            ]
        );
    }

    #[test]
    fn rejects_a_packet_shorter_than_its_header() {
        assert_eq!(
            decode_packet(&[0x01, 0x01, 0x00, 0x07]),
            Err(Error::PacketTooShort { length: 4 })
        );
    }

    #[test]
    fn rejects_a_transport_other_than_d2d() {
        assert_eq!(
            decode_packet(&[0x02, 0x01, 0x00, 0x07, 0x40]),
            Err(Error::UnsupportedTransport { proto: 0x02 })
        );
    }

    #[test]
    fn splits_a_watch_call_into_service_version_and_input() {
        assert_eq!(
            decode_service_call(b"msg_send_ubjson\x00\x01{}"),
            Ok(ServiceCall {
                service: b"msg_send_ubjson".to_vec(),
                version: 1,
                input: b"{}".to_vec()
            })
        );
    }

    #[test]
    fn rejects_a_call_without_a_name_terminator() {
        assert_eq!(
            decode_service_call(b"msg_send_ubjson"),
            Err(Error::MissingServiceName)
        );
    }

    #[test]
    fn rejects_a_call_without_its_version() {
        assert_eq!(
            decode_service_call(b"msg\x00"),
            Err(Error::MissingServiceName)
        );
    }

    #[test]
    fn reads_an_empty_service_reply_as_a_missing_service() {
        assert_eq!(require_service_output(&[]), Err(Error::ServiceNotFound));
    }
}
