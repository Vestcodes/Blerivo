use std::collections::VecDeque;

use super::{
    Ack, Channel, ChunkSize, CommandPacket, DataPacket, DeviceLimits, Error, IncomingTransfer,
    Message, MessageSession, NextWrites, OutgoingTransfer, Packet, PartLength, Request as Command,
    Token, TransferSession, decode_message, decode_packet, seal_open, unseal_open,
};
use crate::session::{Characteristic, Request, Uuid};

const RYEEX_SERVICE: u16 = 0xB167;
pub(super) const RC4_CHANNEL: Characteristic = ryeex_characteristic(0xAA00);
pub(super) const OPEN_CHANNEL: Characteristic = ryeex_characteristic(0xAA01);
pub(super) const VOICE_STREAM: Characteristic = ryeex_characteristic(0xAA02);
const BLE_MINIMUM_MTU: u16 = 23;
const FIRST_TRANSFER_SESSION: u16 = 100;
const PACKETS_PER_BATCH: usize = 4;
const BATCH_PAUSE_MS: u32 = 15;

const fn ryeex_characteristic(uuid: u16) -> Characteristic {
    Characteristic {
        service: Uuid::short(RYEEX_SERVICE),
        uuid: Uuid::short(uuid),
    }
}

/// RbpMsg transfers on 0xAA01 (OPEN) and 0xAA00 (RC4): acks carry no session, so one runs each way per lane.
pub(super) struct Link {
    token: Token,
    att_mtu: u16,
    chunk_size: ChunkSize,
    part_length: PartLength,
    next_transfer: TransferSession,
    open: Lane,
    rc4: Lane,
}

/// The writes a notification calls for, and the RbpMsg it completed with the channel it came on.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Received {
    pub(super) requests: Vec<Request>,
    pub(super) message: Option<(Channel, Message)>,
}

impl Received {
    fn requesting(requests: Vec<Request>) -> Self {
        Received {
            requests,
            message: None,
        }
    }
}

struct Lane {
    characteristic: Characteristic,
    sending: Option<OutgoingTransfer>,
    queued: VecDeque<Vec<u8>>,
    receiving: Option<Receiving>,
}

struct Receiving {
    transfer: IncomingTransfer,
    total: u16,
}

impl Link {
    pub(super) fn new(token: Token) -> Self {
        Link {
            token,
            att_mtu: BLE_MINIMUM_MTU,
            chunk_size: ChunkSize::BEFORE_DEVICE_STATUS,
            part_length: PartLength::BEFORE_DEVICE_STATUS,
            next_transfer: TransferSession(FIRST_TRANSFER_SESSION),
            open: Lane::new(OPEN_CHANNEL),
            rc4: Lane::new(RC4_CHANNEL),
        }
    }

    pub(super) fn exchange_mtu(&mut self, mtu: u16) {
        self.att_mtu = mtu;
    }

    /// DeviceStatus sets the data packet size and the RbpMsg part length.
    pub(super) fn adopt(&mut self, limits: &DeviceLimits) {
        self.chunk_size = ChunkSize::for_mtus(limits.device_mtu, u32::from(self.att_mtu));
        self.part_length = PartLength::for_pb_max(limits.pb_max);
    }

    /// Queues each RbpMsg part of `command` as its own transfer on the command's channel.
    pub(super) fn send(
        &mut self,
        command: &Command,
        session: MessageSession,
    ) -> Result<Vec<Request>, Error> {
        let parts = command.parts(session, self.part_length);
        self.post(command.channel, &parts)
    }

    /// Queues the app's RbpMsg answering a watch request, on the channel the request came on.
    pub(super) fn answer(
        &mut self,
        channel: Channel,
        response: &[u8],
    ) -> Result<Vec<Request>, Error> {
        self.post(channel, &[response.to_vec()])
    }

    /// A value no transfer step waits for, or one that does not parse, calls for nothing.
    pub(super) fn receive(
        &mut self,
        characteristic: Characteristic,
        value: &[u8],
    ) -> Result<Received, Error> {
        let Some(channel) = channel_of(characteristic) else {
            return Ok(Received::default());
        };
        match decode_packet(value) {
            Ok(Packet::Ack(ack)) => self.take_ack(channel, &ack).map(Received::requesting),
            Ok(Packet::Command(command)) => Ok(Received::requesting(
                self.lane(channel).open_receive(&command),
            )),
            Ok(Packet::Data(packet)) => Ok(self.take_data(channel, packet)),
            Err(_) => Ok(Received::default()),
        }
    }

    fn post(&mut self, channel: Channel, messages: &[Vec<u8>]) -> Result<Vec<Request>, Error> {
        let payloads: Vec<Vec<u8>> = messages
            .iter()
            .map(|message| self.seal(channel, message))
            .collect();
        self.lane(channel).queued.extend(payloads);
        self.start_next(channel)
    }

    fn start_next(&mut self, channel: Channel) -> Result<Vec<Request>, Error> {
        let Some(payload) = self.lane(channel).next_payload() else {
            return Ok(Vec::new());
        };
        let session = self.take_transfer_session();
        let transfer = OutgoingTransfer::new(session, &payload, self.chunk_size)?;
        Ok(vec![self.lane(channel).start(transfer)])
    }

    fn take_ack(&mut self, channel: Channel, ack: &Ack) -> Result<Vec<Request>, Error> {
        let lane = self.lane(channel);
        let Some(transfer) = &lane.sending else {
            return Ok(Vec::new());
        };
        match transfer.on_ack(ack)? {
            NextWrites::Packets(packets) => Ok(lane.write_batches(&packets)),
            NextWrites::Done => {
                lane.sending = None;
                self.start_next(channel)
            }
        }
    }

    /// The vendor app asks again for the missing numbers when the last packet arrives with gaps.
    fn take_data(&mut self, channel: Channel, packet: DataPacket) -> Received {
        let lane = self.lane(channel);
        let Some(mut receiving) = lane.receiving.take() else {
            return Received::default();
        };
        let is_last = packet.number == receiving.total;
        match receiving.transfer.push(packet) {
            Ok(Some(payload)) => {
                let ack = lane.write(completion_ack(&receiving.transfer, &payload));
                Received {
                    requests: vec![ack],
                    message: self
                        .open(channel, &payload)
                        .map(|message| (channel, message)),
                }
            }
            Ok(None) if is_last => {
                let ack = lane.write(receiving.transfer.loss_ack());
                lane.receiving = Some(receiving);
                Received::requesting(vec![ack])
            }
            _ => {
                lane.receiving = Some(receiving);
                Received::default()
            }
        }
    }

    fn seal(&self, channel: Channel, message: &[u8]) -> Vec<u8> {
        match channel {
            Channel::Open => seal_open(message),
            Channel::Rc4 => self.token.seal(message),
        }
    }

    /// A payload whose checksum fails, or that holds no RbpMsg, is nothing a step waits for.
    fn open(&self, channel: Channel, payload: &[u8]) -> Option<Message> {
        let message = match channel {
            Channel::Open => unseal_open(payload),
            Channel::Rc4 => self.token.unseal(payload),
        };
        message.and_then(|message| decode_message(&message)).ok()
    }

    /// The vendor app draws it at random from 100, and the watch ignores it, so counting from 100 serves.
    fn take_transfer_session(&mut self) -> TransferSession {
        let session = self.next_transfer;
        let next = session.0.checked_add(1).unwrap_or(FIRST_TRANSFER_SESSION);
        self.next_transfer = TransferSession(next);
        session
    }

    fn lane(&mut self, channel: Channel) -> &mut Lane {
        match channel {
            Channel::Open => &mut self.open,
            Channel::Rc4 => &mut self.rc4,
        }
    }
}

impl Lane {
    fn new(characteristic: Characteristic) -> Self {
        Lane {
            characteristic,
            sending: None,
            queued: VecDeque::new(),
            receiving: None,
        }
    }

    fn next_payload(&mut self) -> Option<Vec<u8>> {
        match self.sending {
            Some(_) => None,
            None => self.queued.pop_front(),
        }
    }

    fn start(&mut self, transfer: OutgoingTransfer) -> Request {
        let command_packet = self.write(transfer.command_packet());
        self.sending = Some(transfer);
        command_packet
    }

    /// The vendor app takes only data transfers that announce packets, and replaces one it was still receiving.
    fn open_receive(&mut self, command: &CommandPacket) -> Vec<Request> {
        let Ok(transfer) = IncomingTransfer::new(command) else {
            return Vec::new();
        };
        let ready = self.write(transfer.ready_ack());
        self.receiving = Some(Receiving {
            transfer,
            total: command.total,
        });
        vec![ready]
    }

    /// The vendor default: four packets, then 15 ms, then the next four.
    fn write_batches(&self, packets: &[Vec<u8>]) -> Vec<Request> {
        let batches: Vec<Vec<Request>> = packets
            .chunks(PACKETS_PER_BATCH)
            .map(|batch| {
                batch
                    .iter()
                    .map(|packet| self.write(packet.clone()))
                    .collect()
            })
            .collect();
        batches.join(&Request::Pause {
            milliseconds: BATCH_PAUSE_MS,
        })
    }

    fn write(&self, value: Vec<u8>) -> Request {
        Request::Write {
            characteristic: self.characteristic,
            value,
            with_response: false,
        }
    }
}

fn channel_of(characteristic: Characteristic) -> Option<Channel> {
    match characteristic {
        OPEN_CHANNEL => Some(Channel::Open),
        RC4_CHANNEL => Some(Channel::Rc4),
        _ => None,
    }
}

fn completion_ack(transfer: &IncomingTransfer, payload: &[u8]) -> Vec<u8> {
    if payload.is_empty() {
        transfer.empty_payload_ack()
    } else {
        transfer.done_ack()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ryeex::{AckCode, Cmd, MessageKind, get_device_run_state, get_device_status};

    const STATUS_QUERY: &str = "0801100518012208080110001a0208015851";
    const RUN_STATE_QUERY: &str = "6bfc9784089c83aa5feb2ed3fa19da4a";
    const OPEN_UNBIND: &str = "080110ea0718372206080110001a007eb7";
    const RC4_HEARTBEAT: &str = "6bfc97351886338d75e236d2f0199cab6e8fc452";
    const READY: &str = "00000101";
    const SUCCESS: &str = "00000100";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn link() -> Link {
        Link::new(Token::from_bytes(&hex("000102030405060708090a0b")).unwrap())
    }

    fn write(characteristic: Characteristic, value: &str) -> Request {
        Request::Write {
            characteristic,
            value: hex(value),
            with_response: false,
        }
    }

    fn long_open_command() -> Command {
        Command {
            cmd: Cmd::PROP_SET,
            channel: Channel::Open,
            body: vec![0xAA; 80],
        }
    }

    fn requests(received: Result<Received, Error>) -> Option<Vec<Request>> {
        received.ok().map(|received| received.requests)
    }

    fn message(received: Result<Received, Error>) -> Option<Message> {
        received
            .ok()
            .and_then(|received| received.message)
            .map(|(_, message)| message)
    }

    fn sending_status() -> Link {
        let mut link = link();
        let _ = link.send(&get_device_status(), MessageSession(1));
        link
    }

    fn receiving(link: &mut Link, characteristic: Characteristic, total: u8) {
        let _ = link.receive(characteristic, &[0, 0, 0, 0, total, 0]);
    }

    fn data_lengths(requests: Option<Vec<Request>>) -> Vec<usize> {
        requests
            .unwrap_or_default()
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.len()),
                _ => None,
            })
            .collect()
    }

    fn first_packet_length_after_device_status(mut link: Link) -> usize {
        link.adopt(&DeviceLimits {
            pb_max: 0,
            device_mtu: 247,
            ble_connection_interval: 0,
        });
        let _ = link.send(&long_open_command(), MessageSession(1));
        data_lengths(requests(link.receive(OPEN_CHANNEL, &hex(READY))))[0]
    }

    #[test]
    fn opens_a_transfer_with_a_cmd_packet_numbered_from_100() {
        assert_eq!(
            link().send(&get_device_status(), MessageSession(1)),
            Ok(vec![write(OPEN_CHANNEL, "0000000001006400")])
        );
    }

    #[test]
    fn writes_the_checksummed_message_once_the_watch_acks_ready() {
        let mut link = sending_status();

        assert_eq!(
            requests(link.receive(OPEN_CHANNEL, &hex(READY))),
            Some(vec![write(OPEN_CHANNEL, &format!("0100{STATUS_QUERY}"))])
        );
    }

    #[test]
    fn seals_an_rc4_message_with_the_token() {
        let mut link = link();
        let _ = link.send(&get_device_run_state(), MessageSession(2));

        assert_eq!(
            requests(link.receive(RC4_CHANNEL, &hex(READY))),
            Some(vec![write(RC4_CHANNEL, &format!("0100{RUN_STATE_QUERY}"))])
        );
    }

    #[test]
    fn pauses_15_ms_after_every_4_packets() {
        let mut link = link();
        let _ = link.send(&long_open_command(), MessageSession(1));
        let pauses: Vec<bool> = requests(link.receive(OPEN_CHANNEL, &hex(READY)))
            .unwrap_or_default()
            .iter()
            .map(|request| matches!(request, Request::Pause { milliseconds: 15 }))
            .collect();

        assert_eq!(pauses, vec![false, false, false, false, true, false, false]);
    }

    #[test]
    fn holds_a_second_transfer_while_the_first_runs() {
        let mut link = sending_status();

        assert_eq!(
            link.send(&get_device_status(), MessageSession(2)),
            Ok(Vec::new())
        );
    }

    #[test]
    fn starts_the_held_transfer_once_the_watch_has_the_first() {
        let mut link = sending_status();
        let _ = link.send(&get_device_status(), MessageSession(2));
        let _ = link.receive(OPEN_CHANNEL, &hex(READY));

        assert_eq!(
            requests(link.receive(OPEN_CHANNEL, &hex(SUCCESS))),
            Some(vec![write(OPEN_CHANNEL, "0000000001006500")])
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_data() {
        let mut link = sending_status();
        let _ = link.receive(OPEN_CHANNEL, &hex(READY));

        assert_eq!(
            link.receive(OPEN_CHANNEL, &hex("00000103")),
            Err(Error::TransferRefused {
                code: AckCode::Timeout
            })
        );
    }

    #[test]
    fn ignores_an_ack_while_nothing_is_sent() {
        assert_eq!(
            link().receive(OPEN_CHANNEL, &hex(READY)),
            Ok(Received::default())
        );
    }

    #[test]
    fn acks_a_watch_transfer_ready() {
        assert_eq!(
            requests(link().receive(OPEN_CHANNEL, &hex("000000000100"))),
            Some(vec![write(OPEN_CHANNEL, READY)])
        );
    }

    #[test]
    fn hands_up_the_message_once_every_packet_is_in() {
        let mut link = link();
        receiving(&mut link, OPEN_CHANNEL, 2);
        let _ = link.receive(OPEN_CHANNEL, &hex(&format!("0200{}", &OPEN_UNBIND[20..])));

        assert_eq!(
            message(link.receive(OPEN_CHANNEL, &hex(&format!("0100{}", &OPEN_UNBIND[..20])))),
            Some(Message {
                kind: MessageKind::Request,
                cmd: Cmd::APP_UNBIND,
                session: MessageSession(55),
                total: 1,
                sn: 0,
                value: Vec::new(),
            })
        );
    }

    #[test]
    fn acks_a_complete_transfer_done() {
        let mut link = link();
        receiving(&mut link, OPEN_CHANNEL, 1);

        assert_eq!(
            requests(link.receive(OPEN_CHANNEL, &hex(&format!("0100{OPEN_UNBIND}")))),
            Some(vec![write(OPEN_CHANNEL, SUCCESS)])
        );
    }

    #[test]
    fn acks_an_empty_joined_payload_as_such() {
        let mut link = link();
        receiving(&mut link, OPEN_CHANNEL, 1);

        assert_eq!(
            requests(link.receive(OPEN_CHANNEL, &hex("0100"))),
            Some(vec![write(OPEN_CHANNEL, "00000104")])
        );
    }

    #[test]
    fn asks_for_the_missing_packets_when_the_last_arrives_with_gaps() {
        let mut link = link();
        receiving(&mut link, OPEN_CHANNEL, 2);

        assert_eq!(
            requests(link.receive(OPEN_CHANNEL, &hex("0200aa"))),
            Some(vec![write(OPEN_CHANNEL, "000001050100")])
        );
    }

    #[test]
    fn opens_an_rc4_message_with_the_token() {
        let mut link = link();
        receiving(&mut link, RC4_CHANNEL, 1);

        assert_eq!(
            message(link.receive(RC4_CHANNEL, &hex(&format!("0100{RC4_HEARTBEAT}"))))
                .map(|message| (message.cmd, message.session)),
            Some((Cmd::CMD_HEARTBEAT_DATA, MessageSession(4_242)))
        );
    }

    #[test]
    fn drops_a_payload_whose_checksum_fails() {
        let mut link = link();
        receiving(&mut link, OPEN_CHANNEL, 1);
        let corrupted = format!("0100{}00", &OPEN_UNBIND[..OPEN_UNBIND.len() - 2]);

        assert_eq!(message(link.receive(OPEN_CHANNEL, &hex(&corrupted))), None);
    }

    #[test]
    fn ignores_a_watch_transfer_that_announces_no_packets() {
        assert_eq!(
            link().receive(OPEN_CHANNEL, &hex("000000000000")),
            Ok(Received::default())
        );
    }

    #[test]
    fn ignores_data_outside_a_transfer() {
        assert_eq!(
            link().receive(OPEN_CHANNEL, &hex(&format!("0100{OPEN_UNBIND}"))),
            Ok(Received::default())
        );
    }

    #[test]
    fn ignores_the_voice_stream() {
        assert_eq!(
            link().receive(VOICE_STREAM, &hex("000000000100")),
            Ok(Received::default())
        );
    }

    #[test]
    fn cuts_packets_to_the_smaller_mtu_less_5_after_device_status() {
        let mut link = link();
        link.exchange_mtu(30);

        assert_eq!(first_packet_length_after_device_status(link), 27);
    }

    #[test]
    fn keeps_18_byte_chunks_when_the_mtu_was_never_exchanged() {
        assert_eq!(first_packet_length_after_device_status(link()), 20);
    }
}
