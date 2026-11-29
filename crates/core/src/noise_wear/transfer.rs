use super::{
    Ack, AckCode, CommandPacket, DataPacket, Error, NextWrites, Protection, SealedMessage,
    TransferSession, seal,
};
use crate::ryeex_family::{NumberedPackets, Reassembly, packet_numbers};

const BLE_PACKET_OVERHEAD: u32 = 5;
const MTU_BEFORE_DEVICE_STATUS: u32 = 247;
const RFCOMM_CHUNK: usize = 988;

/// Payload bytes per data packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkSize(usize);

impl ChunkSize {
    /// BLE until DeviceStatus gives the watch's MTU: the vendor app assumes 247.
    pub const BLE_DEFAULT: ChunkSize =
        ChunkSize((MTU_BEFORE_DEVICE_STATUS - BLE_PACKET_OVERHEAD) as usize);
    /// The classic RFCOMM socket, used instead of GATT once it is connected.
    pub const RFCOMM: ChunkSize = ChunkSize(RFCOMM_CHUNK);

    /// BLE once DeviceStatus has given `device_mtu`: `device_mtu - 5`.
    pub fn for_device_mtu(device_mtu: u32) -> Result<Self, Error> {
        device_mtu
            .checked_sub(BLE_PACKET_OVERHEAD)
            .filter(|&size| size > 0)
            .map(|size| ChunkSize(size as usize))
            .ok_or(Error::MtuTooSmall { device_mtu })
    }
}

/// One Msg part on its way to the watch: write the cmd packet, then follow the watch's acks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingTransfer {
    command: CommandPacket,
    packets: NumberedPackets,
}

impl OutgoingTransfer {
    pub fn new(
        session: TransferSession,
        protection: &impl Protection,
        message: &[u8],
        chunk_size: ChunkSize,
    ) -> Result<Self, Error> {
        let packets = NumberedPackets::new(&seal(protection, message), chunk_size.0)?;
        let command = CommandPacket {
            session,
            format: protection.format(),
            total: packets.total(),
        };
        Ok(OutgoingTransfer { command, packets })
    }

    pub fn command_packet(&self) -> Vec<u8> {
        self.command.encode()
    }

    /// Ready sends every packet, loss resends the listed ones and success ends the transfer.
    pub fn on_ack(&self, ack: &Ack) -> Result<NextWrites, Error> {
        expect_session(self.command.session, ack.session)?;
        match ack.code {
            AckCode::Ready => Ok(NextWrites::Packets(self.packets.all())),
            AckCode::Loss => Ok(NextWrites::Packets(
                self.packets.listed(&ack.packet_numbers)?,
            )),
            AckCode::Success => Ok(NextWrites::Done),
            code => Err(Error::TransferRefused { code }),
        }
    }
}

/// One transfer from the watch: ack its cmd packet ready, push each data packet, then ack done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingTransfer {
    command: CommandPacket,
    reassembly: Reassembly,
}

impl IncomingTransfer {
    pub fn new(command: CommandPacket) -> Self {
        IncomingTransfer {
            command,
            reassembly: Reassembly::new(command.total),
        }
    }

    pub fn ready_ack(&self) -> Vec<u8> {
        self.bare_ack(AckCode::Ready)
    }

    pub fn done_ack(&self) -> Vec<u8> {
        self.bare_ack(AckCode::Success)
    }

    /// For when the data stops arriving: the vendor app waits 10 s plus 200 ms per packet.
    pub fn timeout_ack(&self) -> Vec<u8> {
        self.bare_ack(AckCode::Timeout)
    }

    /// Asks for every packet again, as the vendor app does whenever some are missing.
    pub fn resend_ack(&self) -> Result<Vec<u8>, Error> {
        Ack {
            session: self.command.session,
            code: AckCode::Ready,
            packet_numbers: packet_numbers(self.command.total).collect(),
        }
        .encode()
    }

    /// The joined payload once every number from 1 to the announced total has arrived.
    pub fn push(&mut self, packet: DataPacket) -> Result<Option<SealedMessage>, Error> {
        let payload = self.reassembly.push(packet)?;
        Ok(payload.map(|payload| SealedMessage {
            format: self.command.format,
            payload,
        }))
    }

    fn bare_ack(&self, code: AckCode) -> Vec<u8> {
        Ack {
            session: self.command.session,
            code,
            packet_numbers: Vec::new(),
        }
        .encode()
        .expect("an ack without packet numbers always fits")
    }
}

fn expect_session(expected: TransferSession, actual: TransferSession) -> Result<(), Error> {
    if expected == actual {
        Ok(())
    } else {
        Err(Error::SessionMismatch {
            expected: expected.0,
            actual: actual.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise_wear::{Format, Plain};

    const SESSION: TransferSession = TransferSession(0x1234);
    const CHECK_MESSAGE: &[u8] = b"123456789";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn four_byte_chunks() -> ChunkSize {
        ChunkSize::for_device_mtu(9).unwrap()
    }

    fn check_transfer() -> OutgoingTransfer {
        OutgoingTransfer::new(SESSION, &Plain, CHECK_MESSAGE, four_byte_chunks()).unwrap()
    }

    fn ack(code: AckCode, packet_numbers: Vec<u16>) -> Ack {
        Ack {
            session: SESSION,
            code,
            packet_numbers,
        }
    }

    fn incoming() -> IncomingTransfer {
        IncomingTransfer::new(CommandPacket {
            session: SESSION,
            format: Format::Open,
            total: 3,
        })
    }

    fn data(number: u16, chunk: &str) -> DataPacket {
        DataPacket {
            number,
            chunk: hex(chunk),
        }
    }

    #[test]
    fn assumes_a_242_byte_chunk_before_device_status() {
        assert_eq!(ChunkSize::BLE_DEFAULT, ChunkSize(242));
    }

    #[test]
    fn rejects_an_mtu_that_leaves_no_data() {
        assert_eq!(
            ChunkSize::for_device_mtu(5),
            Err(Error::MtuTooSmall { device_mtu: 5 })
        );
    }

    #[test]
    fn announces_the_packet_count_in_the_command_packet() {
        assert_eq!(check_transfer().command_packet(), hex("0000003412000300"));
    }

    #[test]
    fn sends_every_numbered_packet_when_the_watch_is_ready() {
        assert_eq!(
            check_transfer().on_ack(&ack(AckCode::Ready, vec![])),
            Ok(NextWrites::Packets(vec![
                hex("010031323334"),
                hex("020035363738"),
                hex("030039b129"),
            ]))
        );
    }

    #[test]
    fn resends_only_the_packets_the_watch_lost() {
        assert_eq!(
            check_transfer().on_ack(&ack(AckCode::Loss, vec![3])),
            Ok(NextWrites::Packets(vec![hex("030039b129")]))
        );
    }

    #[test]
    fn finishes_when_the_watch_has_everything() {
        assert_eq!(
            check_transfer().on_ack(&ack(AckCode::Success, vec![])),
            Ok(NextWrites::Done)
        );
    }

    #[test]
    fn rejects_a_loss_ack_for_a_packet_never_sent() {
        assert_eq!(
            check_transfer().on_ack(&ack(AckCode::Loss, vec![4])),
            Err(Error::PacketNumberOutOfRange {
                number: 4,
                total: 3
            })
        );
    }

    #[test]
    fn fails_when_the_watch_is_busy() {
        assert_eq!(
            check_transfer().on_ack(&ack(AckCode::Busy, vec![])),
            Err(Error::TransferRefused {
                code: AckCode::Busy
            })
        );
    }

    #[test]
    fn rejects_an_ack_for_another_transfer() {
        let other = Ack {
            session: TransferSession(0x4321),
            code: AckCode::Ready,
            packet_numbers: vec![],
        };

        assert_eq!(
            check_transfer().on_ack(&other),
            Err(Error::SessionMismatch {
                expected: 0x1234,
                actual: 0x4321
            })
        );
    }

    #[test]
    fn rejects_a_payload_needing_more_than_65535_packets() {
        let one_byte_chunks = ChunkSize::for_device_mtu(6).unwrap();

        assert_eq!(
            OutgoingTransfer::new(SESSION, &Plain, &[0; 65_534], one_byte_chunks),
            Err(Error::TooManyPackets { count: 65_536 })
        );
    }

    #[test]
    fn acks_a_watch_command_packet_as_ready() {
        assert_eq!(incoming().ready_ack(), hex("0000013412010800"));
    }

    #[test]
    fn acks_a_complete_transfer_as_done() {
        assert_eq!(incoming().done_ack(), hex("0000013412000800"));
    }

    #[test]
    fn acks_a_stalled_transfer_as_timed_out() {
        assert_eq!(incoming().timeout_ack(), hex("0000013412030800"));
    }

    #[test]
    fn asks_for_every_packet_again() {
        assert_eq!(
            incoming().resend_ack(),
            Ok(hex("0000013412010e00010002000300"))
        );
    }

    #[test]
    fn joins_packets_in_number_order_whatever_order_they_arrive_in() {
        let mut transfer = incoming();
        transfer.push(data(3, "39b129")).unwrap();
        transfer.push(data(1, "31323334")).unwrap();

        assert_eq!(
            transfer.push(data(2, "35363738")),
            Ok(Some(SealedMessage {
                format: Format::Open,
                payload: seal(&Plain, CHECK_MESSAGE),
            }))
        );
    }
}
