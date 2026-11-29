use std::collections::VecDeque;

use super::{
    ControlFrame, DEFAULT_PACKET_SIZE, Error, READY_FRAME, RECEIVED_FRAME, TransferEvent,
    TransferReceiver, command_writes, decode_control_frame,
};
use crate::session::{Characteristic, Request, Uuid};

const APRICOT_BASE: u128 = 0x0000_0000_0000_1000_8000_0080_7F9B_34FB;
const UUID_PREFIX_SHIFT: u32 = 96;
const SERVICE_PREFIX: u32 = 0x1618_6F00;
pub(super) const REPLIES: Characteristic = apricot_characteristic(0x1618_6F01);
pub(super) const COMMANDS: Characteristic = apricot_characteristic(0x1618_6F02);
const BUSY_RETRY_MS: u32 = 3_000;
const FIRST_PACKET_INDEX: u16 = 1;

/// A UUID on the base the 16186F00 service uses, named by its first 32 bits.
pub(super) const fn apricot_uuid(prefix: u32) -> Uuid {
    Uuid(((prefix as u128) << UUID_PREFIX_SHIFT) | APRICOT_BASE)
}

pub(super) const fn apricot_characteristic(prefix: u32) -> Characteristic {
    Characteristic {
        service: apricot_uuid(SERVICE_PREFIX),
        uuid: apricot_uuid(prefix),
    }
}

/// The packet layer: one command at a time on 6F02, replies joined from 6F01 and acknowledged there.
pub(super) struct Link {
    packet_size: usize,
    sending: Sending,
    queued: VecDeque<Outgoing>,
    replies: TransferReceiver,
}

enum Sending {
    Idle,
    AwaitingReady(Outgoing),
    AwaitingDone(Outgoing),
}

/// `writes[0]` is the count header, so `writes[n]` is packet n.
struct Outgoing {
    writes: Vec<Vec<u8>>,
    completion: Completion,
}

#[derive(Clone, Copy)]
enum Completion {
    WatchDone,
    Written,
}

/// The writes a 6F01 packet calls for, and the SEWear reply it completed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Received {
    pub(super) requests: Vec<Request>,
    pub(super) reply: Option<Vec<u8>>,
}

impl Link {
    pub(super) fn new() -> Self {
        Link {
            packet_size: DEFAULT_PACKET_SIZE,
            sending: Sending::Idle,
            queued: VecDeque::new(),
            replies: TransferReceiver::default(),
        }
    }

    /// Commands queued from now on are cut to this size.
    pub(super) fn adopt_packet_size(&mut self, packet_size: usize) {
        self.packet_size = packet_size;
    }

    /// Nothing is held while idle: a queued command starts as soon as the link frees.
    pub(super) fn is_idle(&self) -> bool {
        matches!(self.sending, Sending::Idle)
    }

    /// Queues a command the watch's done frame completes.
    pub(super) fn send(&mut self, sewear: &[u8]) -> Result<Vec<Request>, Error> {
        self.enqueue(sewear, Completion::WatchDone)
    }

    /// Queues a command the vendor counts done once its packets are written, such as the bind check.
    pub(super) fn send_done_once_written(&mut self, sewear: &[u8]) -> Result<Vec<Request>, Error> {
        self.enqueue(sewear, Completion::Written)
    }

    /// Ready opens the packets, busy retries the header, done frees the next command, resend repeats a packet.
    pub(super) fn take_control(&mut self, frame: &[u8]) -> Vec<Request> {
        let Ok(control) = decode_control_frame(frame) else {
            return Vec::new();
        };
        match (std::mem::replace(&mut self.sending, Sending::Idle), control) {
            (Sending::AwaitingReady(outgoing), ControlFrame::Ready) => self.write_packets(outgoing),
            (Sending::AwaitingReady(outgoing), ControlFrame::Busy) => self.retry(outgoing),
            (Sending::AwaitingDone(_), ControlFrame::Done) => self.start_next(),
            (Sending::AwaitingDone(outgoing), ControlFrame::Resend { index }) => {
                self.resend(outgoing, index)
            }
            (sending, _) => {
                self.sending = sending;
                Vec::new()
            }
        }
    }

    /// A packet that cannot join a reply is nothing the session waits for.
    pub(super) fn take_reply_packet(&mut self, packet: &[u8]) -> Received {
        match self.replies.push(packet) {
            Ok(TransferEvent::HeaderReceived { .. }) => Received {
                requests: vec![write(REPLIES, &READY_FRAME)],
                reply: None,
            },
            Ok(TransferEvent::Complete(sewear)) => Received {
                requests: vec![write(REPLIES, &RECEIVED_FRAME)],
                reply: Some(sewear),
            },
            Ok(TransferEvent::PacketStored) | Err(_) => Received::default(),
        }
    }

    fn enqueue(&mut self, sewear: &[u8], completion: Completion) -> Result<Vec<Request>, Error> {
        let writes = command_writes(sewear, self.packet_size)?;
        self.queued.push_back(Outgoing { writes, completion });
        let idle = matches!(self.sending, Sending::Idle);
        Ok(if idle { self.start_next() } else { Vec::new() })
    }

    fn start_next(&mut self) -> Vec<Request> {
        let Some(outgoing) = self.queued.pop_front() else {
            return Vec::new();
        };
        let header = write(COMMANDS, &outgoing.writes[0]);
        self.sending = Sending::AwaitingReady(outgoing);
        vec![header]
    }

    fn write_packets(&mut self, outgoing: Outgoing) -> Vec<Request> {
        let packets: Vec<Request> = outgoing.writes[1..]
            .iter()
            .map(|packet| write(COMMANDS, packet))
            .collect();
        match outgoing.completion {
            Completion::WatchDone => {
                self.sending = Sending::AwaitingDone(outgoing);
                packets
            }
            Completion::Written => packets.into_iter().chain(self.start_next()).collect(),
        }
    }

    fn retry(&mut self, outgoing: Outgoing) -> Vec<Request> {
        let header = write(COMMANDS, &outgoing.writes[0]);
        self.sending = Sending::AwaitingReady(outgoing);
        vec![
            Request::Pause {
                milliseconds: BUSY_RETRY_MS,
            },
            header,
        ]
    }

    fn resend(&mut self, outgoing: Outgoing, index: u16) -> Vec<Request> {
        let packet = outgoing
            .writes
            .get(usize::from(index))
            .filter(|_| index >= FIRST_PACKET_INDEX)
            .map(|packet| write(COMMANDS, packet));
        self.sending = Sending::AwaitingDone(outgoing);
        packet.into_iter().collect()
    }
}

fn write(characteristic: Characteristic, value: &[u8]) -> Request {
    Request::Write {
        characteristic,
        value: value.to_vec(),
        with_response: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READY: [u8; 6] = [0x00, 0x00, 0x01, 0x01, 0x00, 0x00];
    const BUSY: [u8; 6] = [0x00, 0x00, 0x01, 0x02, 0x00, 0x00];
    const DONE: [u8; 6] = [0x00, 0x00, 0x01, 0x03, 0x00, 0x00];
    const ONE_PACKET: [u8; 6] = [0x00, 0x00, 0x00, 0x00, 0x01, 0x00];
    const INQUIRY: [u8; 2] = [0x08, 0x10];
    const BATTERY: [u8; 2] = [0x08, 0x21];
    const LONG_COMMAND: [u8; 5] = [0xA1, 0xA2, 0xA3, 0xA4, 0xA5];

    fn command(value: &[u8]) -> Request {
        write(COMMANDS, value)
    }

    fn reply_ack(value: &[u8]) -> Request {
        write(REPLIES, value)
    }

    fn sent(sewear: &[u8]) -> Link {
        let mut link = Link::new();
        let _ = link.send(sewear);
        link
    }

    fn cut_to_four_byte_packets() -> Link {
        let mut link = Link::new();
        link.adopt_packet_size(4);
        let _ = link.send(&LONG_COMMAND);
        link
    }

    #[test]
    fn places_6f02_on_the_apricot_base() {
        assert_eq!(
            COMMANDS.uuid,
            Uuid(0x1618_6F02_0000_1000_8000_0080_7F9B_34FB)
        );
    }

    #[test]
    fn writes_only_the_count_header_until_the_watch_is_ready() {
        assert_eq!(Link::new().send(&INQUIRY), Ok(vec![command(&ONE_PACKET)]));
    }

    #[test]
    fn writes_the_packets_once_the_watch_is_ready() {
        assert_eq!(
            sent(&INQUIRY).take_control(&READY),
            vec![command(&[0x01, 0x00, 0x08, 0x10])]
        );
    }

    #[test]
    fn holds_a_second_command_while_the_first_is_in_flight() {
        assert_eq!(sent(&INQUIRY).send(&BATTERY), Ok(Vec::new()));
    }

    #[test]
    fn announces_the_held_command_once_the_watch_is_done() {
        let mut link = sent(&INQUIRY);
        let _ = link.send(&BATTERY);
        let _ = link.take_control(&READY);

        assert_eq!(link.take_control(&DONE), vec![command(&ONE_PACKET)]);
    }

    #[test]
    fn announces_the_next_command_right_after_one_counted_done_once_written() {
        let mut link = Link::new();
        let _ = link.send_done_once_written(&INQUIRY);
        let _ = link.send(&BATTERY);

        assert_eq!(
            link.take_control(&READY),
            vec![command(&[0x01, 0x00, 0x08, 0x10]), command(&ONE_PACKET)]
        );
    }

    #[test]
    fn retries_the_header_3_s_after_the_watch_is_busy() {
        assert_eq!(
            sent(&INQUIRY).take_control(&BUSY),
            vec![
                Request::Pause {
                    milliseconds: 3_000
                },
                command(&ONE_PACKET)
            ]
        );
    }

    #[test]
    fn cuts_commands_to_the_adopted_packet_size() {
        assert_eq!(
            cut_to_four_byte_packets().take_control(&READY),
            vec![
                command(&[0x01, 0x00, 0xA1, 0xA2]),
                command(&[0x02, 0x00, 0xA3, 0xA4]),
                command(&[0x03, 0x00, 0xA5]),
            ]
        );
    }

    #[test]
    fn resends_the_packet_the_watch_lost() {
        let mut link = cut_to_four_byte_packets();
        let _ = link.take_control(&READY);

        assert_eq!(
            link.take_control(&[0x00, 0x00, 0x01, 0x05, 0x02, 0x00]),
            vec![command(&[0x02, 0x00, 0xA3, 0xA4])]
        );
    }

    #[test]
    fn ignores_a_resend_of_packet_0() {
        let mut link = cut_to_four_byte_packets();
        let _ = link.take_control(&READY);

        assert_eq!(
            link.take_control(&[0x00, 0x00, 0x01, 0x05, 0x00, 0x00]),
            Vec::new()
        );
    }

    #[test]
    fn stays_in_flight_on_a_done_before_the_packets() {
        let mut link = sent(&INQUIRY);
        let _ = link.take_control(&DONE);

        assert!(!link.is_idle());
    }

    #[test]
    fn is_idle_once_the_watch_is_done_with_the_last_command() {
        let mut link = sent(&INQUIRY);
        let _ = link.take_control(&READY);
        let _ = link.take_control(&DONE);

        assert!(link.is_idle());
    }

    #[test]
    fn answers_a_reply_header_with_ready_on_6f01() {
        assert_eq!(
            Link::new().take_reply_packet(&ONE_PACKET).requests,
            vec![reply_ack(&READY)]
        );
    }

    #[test]
    fn hands_over_the_joined_reply_and_acknowledges_it_on_6f01() {
        let mut link = Link::new();
        let _ = link.take_reply_packet(&ONE_PACKET);

        assert_eq!(
            link.take_reply_packet(&[0x01, 0x00, 0x08, 0x10]),
            Received {
                requests: vec![reply_ack(&[0x00, 0x00, 0x01, 0x00, 0x00, 0x00])],
                reply: Some(INQUIRY.to_vec()),
            }
        );
    }

    #[test]
    fn ignores_a_reply_packet_before_its_header() {
        assert_eq!(
            Link::new().take_reply_packet(&[0x01, 0x00, 0x08, 0x10]),
            Received::default()
        );
    }
}
