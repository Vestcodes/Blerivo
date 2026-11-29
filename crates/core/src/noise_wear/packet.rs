use super::Error;
use crate::ryeex_family::{
    ACK_PACKET, COMMAND_PACKET, DataPacket, TransferPacket, decode_transfer_packet,
};

const SESSION_OFFSET: usize = 3;
const FORMAT_OFFSET: usize = 5;
const CODE_OFFSET: usize = 5;
const TOTAL_OFFSET: usize = 6;
const LENGTH_OFFSET: usize = 6;
const EVENT_OFFSET: usize = 3;
const EVENT_TYPE: u8 = 0x02;
const COMMAND_LENGTH: usize = 8;
const ACK_HEADER_LENGTH: usize = 8;
const EVENT_LENGTH: usize = 5;
const PACKET_NUMBER_LENGTH: usize = 2;

/// Numbers one transfer in its cmd and ack packets; the sender draws it at random from 255 to 65535.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferSession(pub u16);

/// How the joined payload is protected; JSON is parsed by the vendor SDK but never sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Open,
    Aes,
    Json,
    Other(u8),
}

impl From<u8> for Format {
    fn from(code: u8) -> Self {
        match code {
            0x00 => Format::Open,
            0x01 => Format::Aes,
            0x02 => Format::Json,
            other => Format::Other(other),
        }
    }
}

impl Format {
    fn code(self) -> u8 {
        match self {
            Format::Open => 0x00,
            Format::Aes => 0x01,
            Format::Json => 0x02,
            Format::Other(code) => code,
        }
    }
}

/// Opens a transfer: `total` data packets follow once the receiver acks ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandPacket {
    pub session: TransferSession,
    pub format: Format,
    pub total: u16,
}

impl CommandPacket {
    /// `00 00 00`, session u16 LE, format, total u16 LE.
    pub fn encode(&self) -> Vec<u8> {
        let mut packet = control_header(COMMAND_PACKET, self.session);
        packet.push(self.format.code());
        packet.extend_from_slice(&self.total.to_le_bytes());
        packet
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckCode {
    Success,
    /// From the watch: send the data packets. From the app with numbers: resend those.
    Ready,
    Busy,
    Timeout,
    Cancelled,
    /// From the watch: resend the listed packet numbers.
    Loss,
    Other(u8),
}

impl From<u8> for AckCode {
    fn from(code: u8) -> Self {
        match code {
            0x00 => AckCode::Success,
            0x01 => AckCode::Ready,
            0x02 => AckCode::Busy,
            0x03 => AckCode::Timeout,
            0x04 => AckCode::Cancelled,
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
            AckCode::Busy => 0x02,
            AckCode::Timeout => 0x03,
            AckCode::Cancelled => 0x04,
            AckCode::Loss => 0x05,
            AckCode::Other(code) => code,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ack {
    pub session: TransferSession,
    pub code: AckCode,
    pub packet_numbers: Vec<u16>,
}

impl Ack {
    /// `00 00 01`, session u16 LE, code, total length u16 LE (8 + 2 per number), then the numbers u16 LE.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let length = ACK_HEADER_LENGTH + self.packet_numbers.len() * PACKET_NUMBER_LENGTH;
        let declared_length = u16::try_from(length).map_err(|_| Error::TooManyPackets {
            count: self.packet_numbers.len(),
        })?;
        let mut packet = control_header(ACK_PACKET, self.session);
        packet.push(self.code.code());
        packet.extend_from_slice(&declared_length.to_le_bytes());
        packet.extend(
            self.packet_numbers
                .iter()
                .flat_map(|number| number.to_le_bytes()),
        );
        Ok(packet)
    }
}

/// A watch key or state change outside any transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlEvent {
    Disconnect,
    /// The vendor SDK reports the watch as unbound.
    Reset,
    Reboot,
    CallAnswer,
    CallReject,
    CallMute,
    FindPhoneStart,
    FindPhoneStop,
    CameraEnter,
    CameraShutter,
    CameraExit,
    MusicPlay,
    MusicPause,
    MusicPrevious,
    MusicNext,
    VolumeUp,
    VolumeDown,
    Other(u16),
}

impl From<u16> for ControlEvent {
    fn from(code: u16) -> Self {
        match code {
            0x01 => ControlEvent::Disconnect,
            0x02 => ControlEvent::Reset,
            0x03 => ControlEvent::Reboot,
            0x10 => ControlEvent::CallAnswer,
            0x11 => ControlEvent::CallReject,
            0x12 => ControlEvent::CallMute,
            0x20 => ControlEvent::FindPhoneStart,
            0x21 => ControlEvent::FindPhoneStop,
            0x30 => ControlEvent::CameraEnter,
            0x31 => ControlEvent::CameraShutter,
            0x32 => ControlEvent::CameraExit,
            0x40 => ControlEvent::MusicPlay,
            0x41 => ControlEvent::MusicPause,
            0x42 => ControlEvent::MusicPrevious,
            0x43 => ControlEvent::MusicNext,
            0x44 => ControlEvent::VolumeUp,
            0x45 => ControlEvent::VolumeDown,
            other => ControlEvent::Other(other),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    Command(CommandPacket),
    Ack(Ack),
    Event(ControlEvent),
    Data(DataPacket),
}

/// A value starting `00 00` is a control packet; anything else is a data packet, whose number is never 0.
pub fn decode_packet(value: &[u8]) -> Result<Packet, Error> {
    match decode_transfer_packet(value)? {
        TransferPacket::Control { packet_type, value } => decode_control(packet_type, value),
        TransferPacket::Data(packet) => Ok(Packet::Data(packet)),
    }
}

/// The watch may glue the next packet to an ack, which then ends where its own length field says.
pub(super) fn split_glued_packets(value: &[u8]) -> Vec<&[u8]> {
    match glued_ack_length(value) {
        Some(length) => {
            let (ack, next) = value.split_at(length);
            vec![ack, next]
        }
        None => vec![value],
    }
}

fn glued_ack_length(value: &[u8]) -> Option<usize> {
    let header = value.get(..ACK_HEADER_LENGTH)?;
    let is_ack = header.starts_with(&crate::ryeex_family::control_header(ACK_PACKET));
    let declared = usize::from(u16_at(header, LENGTH_OFFSET));
    let has_more = (ACK_HEADER_LENGTH..value.len()).contains(&declared);
    (is_ack && has_more).then_some(declared)
}

fn decode_control(packet_type: u8, value: &[u8]) -> Result<Packet, Error> {
    match packet_type {
        COMMAND_PACKET => decode_command(value).map(Packet::Command),
        ACK_PACKET => decode_ack(value).map(Packet::Ack),
        EVENT_TYPE => decode_event(value).map(Packet::Event),
        other => Err(Error::UnknownControlType { packet_type: other }),
    }
}

fn decode_command(value: &[u8]) -> Result<CommandPacket, Error> {
    expect_length(value, COMMAND_LENGTH)?;
    Ok(CommandPacket {
        session: session_at(value),
        format: Format::from(value[FORMAT_OFFSET]),
        total: u16_at(value, TOTAL_OFFSET),
    })
}

fn decode_ack(value: &[u8]) -> Result<Ack, Error> {
    if value.len() < ACK_HEADER_LENGTH {
        return Err(Error::PacketTooShort {
            length: value.len(),
        });
    }
    let declared = usize::from(u16_at(value, LENGTH_OFFSET));
    let (numbers, half_number) = value[ACK_HEADER_LENGTH..].as_chunks::<PACKET_NUMBER_LENGTH>();
    if declared != value.len() || !half_number.is_empty() {
        return Err(Error::InvalidAckLength {
            declared,
            actual: value.len(),
        });
    }
    Ok(Ack {
        session: session_at(value),
        code: AckCode::from(value[CODE_OFFSET]),
        packet_numbers: numbers.iter().copied().map(u16::from_le_bytes).collect(),
    })
}

fn decode_event(value: &[u8]) -> Result<ControlEvent, Error> {
    expect_length(value, EVENT_LENGTH)?;
    Ok(ControlEvent::from(u16_at(value, EVENT_OFFSET)))
}

fn control_header(packet_type: u8, session: TransferSession) -> Vec<u8> {
    [
        crate::ryeex_family::control_header(packet_type),
        session.0.to_le_bytes().to_vec(),
    ]
    .concat()
}

fn expect_length(value: &[u8], expected: usize) -> Result<(), Error> {
    if value.len() == expected {
        Ok(())
    } else {
        Err(Error::ControlLengthMismatch {
            expected,
            actual: value.len(),
        })
    }
}

fn session_at(value: &[u8]) -> TransferSession {
    TransferSession(u16_at(value, SESSION_OFFSET))
}

fn u16_at(value: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([value[offset], value[offset + 1]])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: TransferSession = TransferSession(0x1234);

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn encodes_a_command_packet() {
        let command = CommandPacket {
            session: SESSION,
            format: Format::Aes,
            total: 3,
        };

        assert_eq!(command.encode(), hex("0000003412010300"));
    }

    #[test]
    fn encodes_an_ack_with_packet_numbers() {
        let ack = Ack {
            session: SESSION,
            code: AckCode::Ready,
            packet_numbers: vec![2, 5],
        };

        assert_eq!(ack.encode(), Ok(hex("0000013412010c0002000500")));
    }

    #[test]
    fn refuses_an_ack_whose_length_overflows_its_field() {
        let ack = Ack {
            session: SESSION,
            code: AckCode::Ready,
            packet_numbers: vec![1; 32_764],
        };

        assert_eq!(ack.encode(), Err(Error::TooManyPackets { count: 32_764 }));
    }

    #[test]
    fn decodes_a_command_packet() {
        assert_eq!(
            decode_packet(&hex("0000003412000300")),
            Ok(Packet::Command(CommandPacket {
                session: SESSION,
                format: Format::Open,
                total: 3,
            }))
        );
    }

    #[test]
    fn decodes_a_loss_ack_with_its_packet_numbers() {
        assert_eq!(
            decode_packet(&hex("0000013412050c0002000500")),
            Ok(Packet::Ack(Ack {
                session: SESSION,
                code: AckCode::Loss,
                packet_numbers: vec![2, 5],
            }))
        );
    }

    #[test]
    fn decodes_a_find_phone_event() {
        assert_eq!(
            decode_packet(&hex("0000022000")),
            Ok(Packet::Event(ControlEvent::FindPhoneStart))
        );
    }

    #[test]
    fn decodes_a_data_packet() {
        assert_eq!(
            decode_packet(&hex("020035363738")),
            Ok(Packet::Data(DataPacket {
                number: 2,
                chunk: hex("35363738"),
            }))
        );
    }

    #[test]
    fn splits_the_next_packet_off_a_glued_ack() {
        assert_eq!(
            split_glued_packets(&hex("00000134120008000000003412000100")),
            vec![hex("0000013412000800"), hex("0000003412000100")]
        );
    }

    #[test]
    fn keeps_a_loss_ack_with_its_packet_numbers_whole() {
        let loss = hex("0000013412050c0002000500");

        assert_eq!(split_glued_packets(&loss), vec![loss.clone()]);
    }

    #[test]
    fn rejects_a_value_shorter_than_a_packet_number() {
        assert_eq!(
            decode_packet(&[0x00]),
            Err(Error::PacketTooShort { length: 1 })
        );
    }

    #[test]
    fn rejects_an_unknown_control_type() {
        assert_eq!(
            decode_packet(&hex("0000033412")),
            Err(Error::UnknownControlType { packet_type: 0x03 })
        );
    }

    #[test]
    fn rejects_a_command_packet_of_the_wrong_length() {
        assert_eq!(
            decode_packet(&hex("00000034120003")),
            Err(Error::ControlLengthMismatch {
                expected: 8,
                actual: 7
            })
        );
    }

    #[test]
    fn rejects_an_event_of_the_wrong_length() {
        assert_eq!(
            decode_packet(&hex("000002200000")),
            Err(Error::ControlLengthMismatch {
                expected: 5,
                actual: 6
            })
        );
    }

    #[test]
    fn rejects_an_ack_shorter_than_its_header() {
        assert_eq!(
            decode_packet(&hex("00000134120008")),
            Err(Error::PacketTooShort { length: 7 })
        );
    }

    #[test]
    fn rejects_an_ack_whose_declared_length_differs() {
        assert_eq!(
            decode_packet(&hex("0000013412050c000200")),
            Err(Error::InvalidAckLength {
                declared: 12,
                actual: 10
            })
        );
    }

    #[test]
    fn rejects_an_ack_with_half_a_packet_number() {
        assert_eq!(
            decode_packet(&hex("000001341205090002")),
            Err(Error::InvalidAckLength {
                declared: 9,
                actual: 9
            })
        );
    }

    #[test]
    fn maps_every_documented_format_code() {
        let formats: Vec<Format> = (0x00..=0x03).map(Format::from).collect();

        assert_eq!(
            formats,
            vec![Format::Open, Format::Aes, Format::Json, Format::Other(0x03)]
        );
    }

    #[test]
    fn maps_every_documented_ack_code() {
        let codes: Vec<AckCode> = (0x00..=0x06).map(AckCode::from).collect();

        assert_eq!(
            codes,
            vec![
                AckCode::Success,
                AckCode::Ready,
                AckCode::Busy,
                AckCode::Timeout,
                AckCode::Cancelled,
                AckCode::Loss,
                AckCode::Other(0x06)
            ]
        );
    }

    #[test]
    fn writes_back_every_ack_code_it_reads() {
        let round_trips = (0x00..=0x06).all(|code| AckCode::from(code).code() == code);

        assert!(round_trips);
    }

    #[test]
    fn writes_back_every_format_code_it_reads() {
        let round_trips = (0x00..=0x03).all(|code| Format::from(code).code() == code);

        assert!(round_trips);
    }

    #[test]
    fn maps_every_documented_control_event() {
        let codes = [
            0x01, 0x02, 0x03, 0x10, 0x11, 0x12, 0x20, 0x21, 0x30, 0x31, 0x32, 0x40, 0x41, 0x42,
            0x43, 0x44, 0x45, 0x46,
        ];
        let events: Vec<ControlEvent> = codes.into_iter().map(ControlEvent::from).collect();

        assert_eq!(
            events,
            vec![
                ControlEvent::Disconnect,
                ControlEvent::Reset,
                ControlEvent::Reboot,
                ControlEvent::CallAnswer,
                ControlEvent::CallReject,
                ControlEvent::CallMute,
                ControlEvent::FindPhoneStart,
                ControlEvent::FindPhoneStop,
                ControlEvent::CameraEnter,
                ControlEvent::CameraShutter,
                ControlEvent::CameraExit,
                ControlEvent::MusicPlay,
                ControlEvent::MusicPause,
                ControlEvent::MusicPrevious,
                ControlEvent::MusicNext,
                ControlEvent::VolumeUp,
                ControlEvent::VolumeDown,
                ControlEvent::Other(0x46)
            ]
        );
    }
}
