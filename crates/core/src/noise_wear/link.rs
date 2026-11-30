use std::collections::VecDeque;

use super::call::Call;
use super::message::Request as Command;
use super::packet::split_glued_packets;
use super::{
    Ack, ChunkSize, CommandPacket, DataPacket, Error, IncomingTransfer, MessageSession, NextWrites,
    OutgoingTransfer, Packet, Protection, SealedMessage, TransferSession, decode_packet,
};
use crate::session::{Characteristic, Request};

const LOWEST_SESSION_NUMBER: u16 = 255;

/// Numbers transfers and messages; the vendor app draws each at random from 255 to 65535.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionNumbers(u16);

impl SessionNumbers {
    /// Counts up from `first`, which the caller draws at random, staying within 255 to 65535.
    pub fn starting_at(first: u16) -> Self {
        SessionNumbers(first.max(LOWEST_SESSION_NUMBER))
    }

    fn draw(&mut self) -> u16 {
        let number = self.0;
        self.0 = number.checked_add(1).unwrap_or(LOWEST_SESSION_NUMBER);
        number
    }
}

/// B901 carries every Msg part as its own transfer, each packet written without response.
pub(super) struct Link {
    characteristic: Characteristic,
    chunk_size: ChunkSize,
    numbers: SessionNumbers,
    outgoing: VecDeque<OutgoingTransfer>,
    incoming: Option<IncomingTransfer>,
}

/// A command on its way: the writes that open it and the call that waits for its response.
pub(super) struct Sent {
    pub(super) call: Call,
    pub(super) requests: Vec<Request>,
}

/// What one notification asks the app to write, and the watch transfer it completes.
#[derive(Debug, Default)]
pub(super) struct Received {
    pub(super) writes: Vec<Request>,
    pub(super) message: Option<SealedMessage>,
}

impl Link {
    pub(super) fn new(characteristic: Characteristic, numbers: SessionNumbers) -> Self {
        Link {
            characteristic,
            chunk_size: ChunkSize::BLE_DEFAULT,
            numbers,
            outgoing: VecDeque::new(),
            incoming: None,
        }
    }

    pub(super) fn hears(&self, characteristic: Characteristic) -> bool {
        characteristic == self.characteristic
    }

    /// DeviceStatus gives the watch's MTU, which sizes every later data packet.
    pub(super) fn use_device_mtu(&mut self, device_mtu: u32) -> Result<(), Error> {
        self.chunk_size = ChunkSize::for_device_mtu(device_mtu)?;
        Ok(())
    }

    /// A command follows only the response to the one before, so it replaces any transfer still awaiting its last ack.
    pub(super) fn send(
        &mut self,
        command: &Command,
        protection: &impl Protection,
    ) -> Result<Sent, Error> {
        let session = MessageSession(self.numbers.draw());
        self.outgoing = command
            .parts(session)
            .iter()
            .map(|part| {
                let transfer = TransferSession(self.numbers.draw());
                OutgoingTransfer::new(transfer, protection, part, self.chunk_size)
            })
            .collect::<Result<_, _>>()?;
        Ok(Sent {
            call: Call::new(command.cmd, session),
            requests: self.writes(self.next_command_packet()),
        })
    }

    /// The answer to a watch request goes out behind any transfer still awaiting its ack.
    pub(super) fn reply(
        &mut self,
        message: &[u8],
        protection: &impl Protection,
    ) -> Result<Vec<Request>, Error> {
        let session = TransferSession(self.numbers.draw());
        let transfer = OutgoingTransfer::new(session, protection, message, self.chunk_size)?;
        let opening = self.outgoing.is_empty().then(|| transfer.command_packet());
        self.outgoing.push_back(transfer);
        Ok(self.writes(opening.into_iter().collect()))
    }

    pub(super) fn take(&mut self, value: &[u8]) -> Result<Received, Error> {
        let mut received = Received::default();
        for packet in split_glued_packets(value) {
            let next = self.take_packet(packet)?;
            received.writes.extend(next.writes);
            received.message = received.message.or(next.message);
        }
        Ok(received)
    }

    /// Control events, and control types the codec does not know, take no part in a sync.
    fn take_packet(&mut self, value: &[u8]) -> Result<Received, Error> {
        match decode_packet(value) {
            Ok(Packet::Ack(ack)) => self.take_ack(&ack),
            Ok(Packet::Command(opening)) => Ok(self.open_incoming(opening)),
            Ok(Packet::Data(packet)) => self.take_data(packet),
            Ok(Packet::Event(_)) | Err(Error::UnknownControlType { .. }) => Ok(Received::default()),
            Err(error) => Err(error),
        }
    }

    /// An ack for another transfer, or with none outgoing, is not for this link.
    fn take_ack(&mut self, ack: &Ack) -> Result<Received, Error> {
        let Some(transfer) = self.outgoing.front() else {
            return Ok(Received::default());
        };
        match transfer.on_ack(ack) {
            Ok(NextWrites::Packets(packets)) => Ok(self.writing(packets)),
            Ok(NextWrites::Done) => {
                self.outgoing.pop_front();
                Ok(self.writing(self.next_command_packet()))
            }
            Err(Error::SessionMismatch { .. }) => Ok(Received::default()),
            Err(error) => Err(error),
        }
    }

    /// A new transfer from the watch replaces one that never completed.
    fn open_incoming(&mut self, opening: CommandPacket) -> Received {
        let transfer = IncomingTransfer::new(opening);
        let ready = transfer.ready_ack();
        self.incoming = Some(transfer);
        self.writing(vec![ready])
    }

    fn take_data(&mut self, packet: DataPacket) -> Result<Received, Error> {
        let Some(transfer) = self.incoming.as_mut() else {
            return Ok(Received::default());
        };
        let Some(message) = transfer.push(packet)? else {
            return Ok(Received::default());
        };
        let done = transfer.done_ack();
        self.incoming = None;
        Ok(Received {
            message: Some(message),
            ..self.writing(vec![done])
        })
    }

    fn next_command_packet(&self) -> Vec<Vec<u8>> {
        self.outgoing
            .front()
            .map(OutgoingTransfer::command_packet)
            .into_iter()
            .collect()
    }

    fn writing(&self, values: Vec<Vec<u8>>) -> Received {
        Received {
            writes: self.writes(values),
            message: None,
        }
    }

    fn writes(&self, values: Vec<Vec<u8>>) -> Vec<Request> {
        values
            .into_iter()
            .map(|value| Request::Write {
                characteristic: self.characteristic,
                value,
                with_response: false,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise_wear::{AckCode, Cmd, Plain, get_device_status};
    use crate::session::Uuid;

    const PACKETS: Characteristic = Characteristic {
        service: Uuid::short(0xB167),
        uuid: Uuid::short(0xB901),
    };

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn sending(command: &Command) -> Link {
        let mut link = Link::new(PACKETS, SessionNumbers::starting_at(0x1000));
        let _ = link.send(command, &Plain);
        link
    }

    fn written(received: Result<Received, Error>) -> Result<Vec<Vec<u8>>, Error> {
        received.map(|received| {
            received
                .writes
                .into_iter()
                .filter_map(|request| match request {
                    Request::Write { value, .. } => Some(value),
                    _ => None,
                })
                .collect()
        })
    }

    #[test]
    fn starts_session_numbers_no_lower_than_255() {
        assert_eq!(SessionNumbers::starting_at(3).draw(), 255);
    }

    #[test]
    fn wraps_session_numbers_from_65535_back_to_255() {
        let mut numbers = SessionNumbers::starting_at(65_535);
        numbers.draw();

        assert_eq!(numbers.draw(), 255);
    }

    #[test]
    fn opens_the_next_part_once_the_watch_has_the_first() {
        let long = Command {
            cmd: Cmd::PROP_SET,
            body: vec![0xAA; 16_385],
        };
        let mut link = sending(&long);

        assert_eq!(
            written(link.take(&hex("0000010110000800"))),
            Ok(vec![hex("0000000210000100")])
        );
    }

    #[test]
    fn ignores_an_ack_for_another_transfer() {
        let mut link = sending(&get_device_status());

        assert_eq!(written(link.take(&hex("0000012143010800"))), Ok(vec![]));
    }

    #[test]
    fn fails_when_the_watch_is_busy() {
        let mut link = sending(&get_device_status());

        assert_eq!(
            written(link.take(&hex("0000010110020800"))),
            Err(Error::TransferRefused {
                code: AckCode::Busy
            })
        );
    }

    #[test]
    fn ignores_data_before_the_watch_opens_a_transfer() {
        let mut link = sending(&get_device_status());

        assert_eq!(written(link.take(&hex("0100aabb"))), Ok(vec![]));
    }

    #[test]
    fn rejects_data_beyond_the_count_the_watch_announced() {
        let mut link = sending(&get_device_status());
        let _ = link.take(&hex("0000000120000100"));

        assert_eq!(
            written(link.take(&hex("0200aabb"))),
            Err(Error::PacketNumberOutOfRange {
                number: 2,
                total: 1
            })
        );
    }

    #[test]
    fn ignores_a_find_phone_event() {
        let mut link = sending(&get_device_status());

        assert_eq!(written(link.take(&hex("0000022000"))), Ok(vec![]));
    }

    #[test]
    fn ignores_a_control_type_the_codec_does_not_know() {
        let mut link = sending(&get_device_status());

        assert_eq!(written(link.take(&hex("0000033412"))), Ok(vec![]));
    }

    fn replies(link: &mut Link) -> Vec<Vec<u8>> {
        written(link.reply(b"ab", &Plain).map(|writes| Received {
            writes,
            message: None,
        }))
        .unwrap_or_default()
    }

    #[test]
    fn opens_a_reply_at_once_when_no_transfer_awaits_its_ack() {
        let mut link = Link::new(PACKETS, SessionNumbers::starting_at(0x1000));

        assert_eq!(replies(&mut link), vec![hex("0000000010000100")]);
    }

    #[test]
    fn queues_a_reply_behind_a_transfer_awaiting_its_ack() {
        let mut link = sending(&Command {
            cmd: Cmd::PROP_SET,
            body: Vec::new(),
        });

        assert_eq!(replies(&mut link), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn opens_a_queued_reply_once_the_earlier_transfer_is_acked() {
        let mut link = sending(&Command {
            cmd: Cmd::PROP_SET,
            body: Vec::new(),
        });
        let _ = replies(&mut link);

        assert_eq!(
            written(link.take(&hex("0000010110000800"))),
            Ok(vec![hex("0000000210000100")])
        );
    }
}
