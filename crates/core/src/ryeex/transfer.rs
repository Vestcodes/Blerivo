use super::{
    Ack, AckCode, CommandKind, CommandPacket, DataPacket, Error, NextWrites, TransferSession,
};
use crate::ryeex_family::{NumberedPackets, Reassembly};

const BLE_PACKET_OVERHEAD: u32 = 5;
const MIN_BLE_MTU: u32 = 23;

/// Payload bytes per data packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkSize(usize);

impl ChunkSize {
    /// Until DeviceStatus gives the watch's MTU: the 23-byte BLE minimum less 5.
    pub const BEFORE_DEVICE_STATUS: ChunkSize =
        ChunkSize((MIN_BLE_MTU - BLE_PACKET_OVERHEAD) as usize);

    /// `min(device_mtu, att_mtu) - 5`, or the default when either is below 23 (an absent device_mtu is 0).
    pub fn for_mtus(device_mtu: u32, att_mtu: u32) -> Self {
        let mtu = device_mtu.min(att_mtu);
        if mtu < MIN_BLE_MTU {
            return ChunkSize::BEFORE_DEVICE_STATUS;
        }
        ChunkSize((mtu - BLE_PACKET_OVERHEAD) as usize)
    }
}

/// One sealed RbpMsg part on its way to the watch: write the cmd packet, then follow the watch's acks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingTransfer {
    session: TransferSession,
    packets: NumberedPackets,
}

impl OutgoingTransfer {
    pub fn new(
        session: TransferSession,
        payload: &[u8],
        chunk_size: ChunkSize,
    ) -> Result<Self, Error> {
        let packets = NumberedPackets::new(payload, chunk_size.0)?;
        Ok(OutgoingTransfer { session, packets })
    }

    pub fn command_packet(&self) -> Vec<u8> {
        CommandPacket {
            kind: CommandKind::DataTransfer,
            total: self.packets.total(),
            session: Some(self.session),
        }
        .encode()
    }

    /// Ready sends every packet, loss resends the listed ones, success ends it; any other code fails it.
    pub fn on_ack(&self, ack: &Ack) -> Result<NextWrites, Error> {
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
    reassembly: Reassembly,
}

impl IncomingTransfer {
    /// Only a data transfer that announces at least one packet is accepted, as the vendor app does.
    pub fn new(command: &CommandPacket) -> Result<Self, Error> {
        if let CommandKind::Other(kind) = command.kind {
            return Err(Error::NotDataTransfer { kind });
        }
        if command.total == 0 {
            return Err(Error::EmptyTransfer);
        }
        Ok(IncomingTransfer {
            reassembly: Reassembly::new(command.total),
        })
    }

    pub fn ready_ack(&self) -> Vec<u8> {
        bare_ack(AckCode::Ready)
    }

    pub fn done_ack(&self) -> Vec<u8> {
        bare_ack(AckCode::Success)
    }

    /// For when the data stops: the vendor app waits 10 s plus 200 ms per packet.
    pub fn timeout_ack(&self) -> Vec<u8> {
        bare_ack(AckCode::Timeout)
    }

    /// For a complete transfer whose joined payload is empty.
    pub fn empty_payload_ack(&self) -> Vec<u8> {
        bare_ack(AckCode::EmptyPayload)
    }

    /// Asks for the numbers still missing; the vendor app sends it every 3 s plus 100 ms per packet.
    pub fn loss_ack(&self) -> Vec<u8> {
        Ack {
            code: AckCode::Loss,
            packet_numbers: self.reassembly.missing(),
        }
        .encode()
    }

    /// The joined payload once every number from 1 to the announced total has arrived.
    pub fn push(&mut self, packet: DataPacket) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.reassembly.push(packet)?)
    }
}

fn bare_ack(code: AckCode) -> Vec<u8> {
    Ack {
        code,
        packet_numbers: Vec::new(),
    }
    .encode()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: TransferSession = TransferSession(0x1234);
    const CHECK_PAYLOAD: &[u8] = b"123456789";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn check_transfer() -> OutgoingTransfer {
        OutgoingTransfer::new(SESSION, CHECK_PAYLOAD, ChunkSize(4)).unwrap()
    }

    fn ack(code: AckCode, packet_numbers: Vec<u16>) -> Ack {
        Ack {
            code,
            packet_numbers,
        }
    }

    fn command(kind: CommandKind, total: u16) -> CommandPacket {
        CommandPacket {
            kind,
            total,
            session: None,
        }
    }

    fn incoming() -> IncomingTransfer {
        IncomingTransfer::new(&command(CommandKind::DataTransfer, 3)).unwrap()
    }

    fn data(number: u16, chunk: &str) -> DataPacket {
        DataPacket {
            number,
            chunk: hex(chunk),
        }
    }

    #[test]
    fn assumes_18_byte_chunks_before_device_status() {
        assert_eq!(ChunkSize::BEFORE_DEVICE_STATUS, ChunkSize(18));
    }

    #[test]
    fn takes_the_smaller_mtu_less_5() {
        assert_eq!(ChunkSize::for_mtus(247, 185), ChunkSize(180));
    }

    #[test]
    fn falls_back_to_18_bytes_when_the_watch_gives_no_mtu() {
        assert_eq!(ChunkSize::for_mtus(0, 247), ChunkSize(18));
    }

    #[test]
    fn accepts_the_23_byte_minimum() {
        assert_eq!(ChunkSize::for_mtus(23, 247), ChunkSize(18));
    }

    #[test]
    fn announces_the_packet_count_and_session_in_the_cmd_packet() {
        assert_eq!(check_transfer().command_packet(), hex("0000000003003412"));
    }

    #[test]
    fn sends_every_numbered_packet_when_the_watch_is_ready() {
        assert_eq!(
            check_transfer().on_ack(&ack(AckCode::Ready, vec![])),
            Ok(NextWrites::Packets(vec![
                hex("010031323334"),
                hex("020035363738"),
                hex("030039"),
            ]))
        );
    }

    #[test]
    fn resends_only_the_packets_the_watch_lost() {
        assert_eq!(
            check_transfer().on_ack(&ack(AckCode::Loss, vec![3])),
            Ok(NextWrites::Packets(vec![hex("030039")]))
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
    fn fails_on_any_other_ack_code() {
        assert_eq!(
            check_transfer().on_ack(&ack(AckCode::Other(0x02), vec![])),
            Err(Error::TransferRefused {
                code: AckCode::Other(0x02)
            })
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
    fn rejects_a_payload_needing_more_than_65535_packets() {
        assert_eq!(
            OutgoingTransfer::new(SESSION, &[0; 65_536 * 18], ChunkSize::BEFORE_DEVICE_STATUS),
            Err(Error::TooManyPackets { count: 65_536 })
        );
    }

    #[test]
    fn refuses_a_transfer_that_is_not_a_data_transfer() {
        assert_eq!(
            IncomingTransfer::new(&command(CommandKind::Other(0x01), 3)),
            Err(Error::NotDataTransfer { kind: 0x01 })
        );
    }

    #[test]
    fn refuses_a_transfer_without_packets() {
        assert_eq!(
            IncomingTransfer::new(&command(CommandKind::DataTransfer, 0)),
            Err(Error::EmptyTransfer)
        );
    }

    #[test]
    fn acks_a_watch_cmd_packet_as_ready() {
        assert_eq!(incoming().ready_ack(), hex("00000101"));
    }

    #[test]
    fn acks_a_complete_transfer_as_done() {
        assert_eq!(incoming().done_ack(), hex("00000100"));
    }

    #[test]
    fn acks_a_stalled_transfer_as_timed_out() {
        assert_eq!(incoming().timeout_ack(), hex("00000103"));
    }

    #[test]
    fn acks_an_empty_joined_payload() {
        assert_eq!(incoming().empty_payload_ack(), hex("00000104"));
    }

    #[test]
    fn asks_for_the_packets_still_missing() {
        let mut transfer = incoming();
        transfer.push(data(2, "35363738")).unwrap();

        assert_eq!(transfer.loss_ack(), hex("0000010501000300"));
    }

    #[test]
    fn joins_the_packets_once_all_have_arrived() {
        let mut transfer = incoming();
        transfer.push(data(3, "39")).unwrap();
        transfer.push(data(1, "31323334")).unwrap();

        assert_eq!(
            transfer.push(data(2, "35363738")),
            Ok(Some(CHECK_PAYLOAD.to_vec()))
        );
    }
}
