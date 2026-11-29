use super::{DataPacket, Error, Token};
use crate::ryeex_family::{
    ACK_PACKET, COMMAND_PACKET, TransferPacket, control_header, decode_transfer_packet,
};

const KIND_OFFSET: usize = 3;
const TOTAL_OFFSET: usize = 4;
const SESSION_OFFSET: usize = 6;
const CODE_OFFSET: usize = 3;
const COMMAND_LENGTH_WITHOUT_SESSION: usize = 6;
const COMMAND_LENGTH_WITH_SESSION: usize = 8;
const ACK_HEADER_LENGTH: usize = 4;
const MAX_ACK_LENGTH: usize = 20;
const PACKET_NUMBER_LENGTH: usize = 2;
const DISCONNECT_PACKET: u8 = 0x02;
const DISCONNECT_MARKER: u8 = 0x01;
const DATA_TRANSFER: u8 = 0x00;
const HIGHEST_ACK_CODE: u8 = 0x05;

/// Numbers one transfer in its cmd packet; acks do not echo it, so one transfer runs per characteristic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferSession(pub u16);

/// The cmd packet's type byte; the facts name only 00, though the vendor parser takes 01 to 06 too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    DataTransfer,
    Other(u8),
}

impl From<u8> for CommandKind {
    fn from(code: u8) -> Self {
        match code {
            DATA_TRANSFER => CommandKind::DataTransfer,
            other => CommandKind::Other(other),
        }
    }
}

impl CommandKind {
    fn code(self) -> u8 {
        match self {
            CommandKind::DataTransfer => DATA_TRANSFER,
            CommandKind::Other(code) => code,
        }
    }
}

/// Opens a transfer: `total` data packets follow once the receiver acks ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandPacket {
    pub kind: CommandKind,
    pub total: u16,
    /// The app always sends one; the watch may leave it out.
    pub session: Option<TransferSession>,
}

impl CommandPacket {
    /// `00 00 00`, kind, total u16 LE, then the session u16 LE when there is one.
    pub fn encode(&self) -> Vec<u8> {
        let mut packet = control_header(COMMAND_PACKET);
        packet.push(self.kind.code());
        packet.extend_from_slice(&self.total.to_le_bytes());
        if let Some(session) = self.session {
            packet.extend_from_slice(&session.0.to_le_bytes());
        }
        packet
    }
}

/// 02 is accepted by the vendor parser without a stated meaning, so it stays `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckCode {
    Success,
    Ready,
    /// Sent by the app when the data stops arriving.
    Timeout,
    /// Sent by the app when the joined payload is empty.
    EmptyPayload,
    /// Resend the listed packet numbers.
    Loss,
    Other(u8),
}

impl From<u8> for AckCode {
    fn from(code: u8) -> Self {
        match code {
            0x00 => AckCode::Success,
            0x01 => AckCode::Ready,
            0x03 => AckCode::Timeout,
            0x04 => AckCode::EmptyPayload,
            0x05 => AckCode::Loss,
            other => AckCode::Other(other),
        }
    }
}

impl AckCode {
    fn code(self) -> u8 {
        match self {
            AckCode::Success => 0x00,
            AckCode::Ready => 0x01,
            AckCode::Timeout => 0x03,
            AckCode::EmptyPayload => 0x04,
            AckCode::Loss => 0x05,
            AckCode::Other(code) => code,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ack {
    pub code: AckCode,
    pub packet_numbers: Vec<u16>,
}

impl Ack {
    /// `00 00 01`, code, then the numbers u16 LE; the app lists every missing number, however many.
    pub fn encode(&self) -> Vec<u8> {
        let mut packet = control_header(ACK_PACKET);
        packet.push(self.code.code());
        packet.extend(
            self.packet_numbers
                .iter()
                .flat_map(|number| number.to_le_bytes()),
        );
        packet
    }
}

/// Written once to 0xAA01 before the app closes the link on purpose: `00 00 02`, session u16 LE, then
/// `01` and the session bytes RC4-sealed with the token; the facts do not name the `01`.
pub fn disconnect_notice(session: TransferSession, token: &Token) -> Vec<u8> {
    let session_bytes = session.0.to_le_bytes();
    let mut sealed = [&[DISCONNECT_MARKER][..], &session_bytes].concat();
    token.apply(&mut sealed);
    [
        control_header(DISCONNECT_PACKET),
        session_bytes.to_vec(),
        sealed,
    ]
    .concat()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    Command(CommandPacket),
    Ack(Ack),
    Data(DataPacket),
}

/// A value starting `00 00` is a control packet; anything else is a data packet, whose number is never 0.
pub fn decode_packet(value: &[u8]) -> Result<Packet, Error> {
    match decode_transfer_packet(value)? {
        TransferPacket::Control { packet_type, value } => decode_control(packet_type, value),
        TransferPacket::Data(packet) => Ok(Packet::Data(packet)),
    }
}

fn decode_control(packet_type: u8, value: &[u8]) -> Result<Packet, Error> {
    match packet_type {
        COMMAND_PACKET => decode_command(value).map(Packet::Command),
        ACK_PACKET => decode_ack(value).map(Packet::Ack),
        other => Err(Error::UnknownControlType { packet_type: other }),
    }
}

fn decode_command(value: &[u8]) -> Result<CommandPacket, Error> {
    let session = match value.len() {
        COMMAND_LENGTH_WITHOUT_SESSION => None,
        COMMAND_LENGTH_WITH_SESSION => Some(TransferSession(u16_at(value, SESSION_OFFSET))),
        length => return Err(Error::CommandLength { length }),
    };
    Ok(CommandPacket {
        kind: CommandKind::from(value[KIND_OFFSET]),
        total: u16_at(value, TOTAL_OFFSET),
        session,
    })
}

/// 4 to 20 bytes, even, code at most 05, and a loss ack lists at least one number.
fn decode_ack(value: &[u8]) -> Result<Ack, Error> {
    let length = value.len();
    let (numbers, half_number) = value
        .get(ACK_HEADER_LENGTH..)
        .filter(|_| length <= MAX_ACK_LENGTH)
        .map(<[u8]>::as_chunks::<PACKET_NUMBER_LENGTH>)
        .ok_or(Error::AckLength { length })?;
    if !half_number.is_empty() {
        return Err(Error::AckLength { length });
    }
    let code = value[CODE_OFFSET];
    if code > HIGHEST_ACK_CODE {
        return Err(Error::UnknownAckCode { code });
    }
    let ack = Ack {
        code: AckCode::from(code),
        packet_numbers: numbers.iter().copied().map(u16::from_le_bytes).collect(),
    };
    if ack.code == AckCode::Loss && ack.packet_numbers.is_empty() {
        return Err(Error::LossWithoutNumbers);
    }
    Ok(ack)
}

fn u16_at(value: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([value[offset], value[offset + 1]])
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

    #[test]
    fn encodes_the_app_cmd_packet_with_its_session() {
        let command = CommandPacket {
            kind: CommandKind::DataTransfer,
            total: 3,
            session: Some(TransferSession(0x1234)),
        };

        assert_eq!(command.encode(), hex("0000000003003412"));
    }

    #[test]
    fn seals_the_disconnect_notice_with_the_token() {
        let token = Token::from_bytes(&hex("000102030405060708090a0b")).unwrap();

        assert_eq!(
            disconnect_notice(TransferSession(0x1234), &token),
            hex("000002341262c995")
        );
    }

    #[test]
    fn decodes_an_eight_byte_watch_cmd_packet() {
        assert_eq!(
            decode_packet(&hex("0000000002003412")),
            Ok(Packet::Command(CommandPacket {
                kind: CommandKind::DataTransfer,
                total: 2,
                session: Some(TransferSession(0x1234)),
            }))
        );
    }

    #[test]
    fn decodes_a_six_byte_watch_cmd_packet_without_a_session() {
        assert_eq!(
            decode_packet(&hex("000000000200")),
            Ok(Packet::Command(CommandPacket {
                kind: CommandKind::DataTransfer,
                total: 2,
                session: None,
            }))
        );
    }

    #[test]
    fn keeps_an_unnamed_cmd_kind() {
        assert_eq!(
            decode_packet(&hex("000000030200")),
            Ok(Packet::Command(CommandPacket {
                kind: CommandKind::Other(0x03),
                total: 2,
                session: None,
            }))
        );
    }

    #[test]
    fn rejects_a_cmd_packet_of_seven_bytes() {
        assert_eq!(
            decode_packet(&hex("00000000020034")),
            Err(Error::CommandLength { length: 7 })
        );
    }

    #[test]
    fn encodes_a_loss_ack_with_every_missing_number() {
        let ack = Ack {
            code: AckCode::Loss,
            packet_numbers: (1..=9).collect(),
        };

        assert_eq!(ack.encode().len(), 22);
    }

    #[test]
    fn decodes_a_loss_ack_with_its_packet_numbers() {
        assert_eq!(
            decode_packet(&hex("0000010502000500")),
            Ok(Packet::Ack(Ack {
                code: AckCode::Loss,
                packet_numbers: vec![2, 5],
            }))
        );
    }

    #[test]
    fn decodes_an_ack_of_twenty_bytes() {
        let ack = [hex("00000105"), [0x01, 0x00].repeat(8)].concat();

        assert_eq!(
            decode_packet(&ack).map(|packet| matches!(packet, Packet::Ack(_))),
            Ok(true)
        );
    }

    #[test]
    fn rejects_an_ack_of_twenty_two_bytes() {
        let ack = [hex("00000105"), [0x01, 0x00].repeat(9)].concat();

        assert_eq!(decode_packet(&ack), Err(Error::AckLength { length: 22 }));
    }

    #[test]
    fn rejects_an_ack_shorter_than_its_header() {
        assert_eq!(
            decode_packet(&hex("000001")),
            Err(Error::AckLength { length: 3 })
        );
    }

    #[test]
    fn rejects_an_ack_with_half_a_packet_number() {
        assert_eq!(
            decode_packet(&hex("0000010502")),
            Err(Error::AckLength { length: 5 })
        );
    }

    #[test]
    fn rejects_an_ack_code_above_05() {
        assert_eq!(
            decode_packet(&hex("00000106")),
            Err(Error::UnknownAckCode { code: 0x06 })
        );
    }

    #[test]
    fn rejects_a_loss_ack_without_numbers() {
        assert_eq!(
            decode_packet(&hex("00000105")),
            Err(Error::LossWithoutNumbers)
        );
    }

    #[test]
    fn rejects_a_disconnect_notice_from_the_watch() {
        assert_eq!(
            decode_packet(&hex("0000023412000000")),
            Err(Error::UnknownControlType { packet_type: 0x02 })
        );
    }

    #[test]
    fn decodes_a_data_packet() {
        assert_eq!(
            decode_packet(&hex("0100aabb")),
            Ok(Packet::Data(DataPacket {
                number: 1,
                chunk: hex("aabb"),
            }))
        );
    }

    #[test]
    fn reports_a_value_too_short_for_any_packet() {
        assert_eq!(
            decode_packet(&[0x00]),
            Err(Error::PacketTooShort { length: 1 })
        );
    }

    #[test]
    fn maps_every_documented_ack_code() {
        let codes: Vec<AckCode> = (0x00..=0x05).map(AckCode::from).collect();

        assert_eq!(
            codes,
            vec![
                AckCode::Success,
                AckCode::Ready,
                AckCode::Other(0x02),
                AckCode::Timeout,
                AckCode::EmptyPayload,
                AckCode::Loss
            ]
        );
    }

    #[test]
    fn writes_back_every_ack_code_it_reads() {
        let round_trips = (0x00..=0x05).all(|code| AckCode::from(code).code() == code);

        assert!(round_trips);
    }

    #[test]
    fn writes_back_every_cmd_kind_it_reads() {
        let round_trips = (0x00..=0x06).all(|code| CommandKind::from(code).code() == code);

        assert!(round_trips);
    }
}
