use std::collections::{BTreeMap, VecDeque};

use super::Error;
use crate::session::{Characteristic, Request, Uuid};

pub(super) const PROTOBUF_REPLIES: Uuid = Uuid(0x1618_6F01_0000_1000_8000_0080_7F9B_34FB);
pub(super) const PROTOBUF_CONTROL: Uuid = Uuid(0x1618_6F02_0000_1000_8000_0080_7F9B_34FB);
pub(super) const SPORT_RECORDS: Uuid = Uuid(0x1618_6F03_0000_1000_8000_0080_7F9B_34FB);
const PACKET_SIZE: usize = 20;
const INDEX_LENGTH: usize = 2;
const COUNT_HEADER_LENGTH: usize = 6;
const COUNT_HEADER_PREFIX: [u8; 4] = [0x00, 0x00, 0x00, 0x00];
const READY_FRAME: [u8; 6] = [0x00, 0x00, 0x01, 0x01, 0x00, 0x00];
const RECEIVED_FRAME: [u8; 6] = [0x00, 0x00, 0x01, 0x00, 0x00, 0x00];

/// The three characteristics of the watch's protobuf service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WearChannel {
    /// 6F01: the watch's protobuf replies.
    pub(super) replies: Characteristic,
    /// 6F02: the phone's protobuf commands.
    pub(super) commands: Characteristic,
    /// 6F03: the watch's binary sport records.
    pub(super) records: Characteristic,
}

impl WearChannel {
    /// `None` unless the watch has all three; a legacy-only watch has no workouts to take.
    pub(super) fn find(characteristics: &[Characteristic]) -> Option<Self> {
        let find = |uuid| {
            characteristics
                .iter()
                .copied()
                .find(|characteristic| characteristic.uuid == uuid)
        };
        Some(WearChannel {
            replies: find(PROTOBUF_REPLIES)?,
            commands: find(PROTOBUF_CONTROL)?,
            records: find(SPORT_RECORDS)?,
        })
    }
}

/// What a notification on the protobuf service completed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Heard {
    pub(super) requests: Vec<Request>,
    pub(super) reply: Option<Vec<u8>>,
    pub(super) record: Option<Vec<u8>>,
    pub(super) command_accepted: bool,
}

/// One command at a time on 6F02, and the transfers the watch starts on 6F01 and 6F03.
pub(super) struct WearLink {
    channel: WearChannel,
    queued: VecDeque<Vec<Vec<u8>>>,
    sending: Sending,
    replies: TransferReceiver,
    records: TransferReceiver,
}

enum Sending {
    Idle,
    AwaitingReady(Vec<Vec<u8>>),
    AwaitingAccepted,
}

impl WearLink {
    pub(super) fn new(channel: WearChannel) -> Self {
        WearLink {
            channel,
            queued: VecDeque::new(),
            sending: Sending::Idle,
            replies: TransferReceiver::default(),
            records: TransferReceiver::default(),
        }
    }

    pub(super) fn hears(&self, characteristic: Characteristic) -> bool {
        [
            self.channel.replies,
            self.channel.commands,
            self.channel.records,
        ]
        .contains(&characteristic)
    }

    /// True once the watch has accepted every command queued so far.
    pub(super) fn is_idle(&self) -> bool {
        matches!(self.sending, Sending::Idle) && self.queued.is_empty()
    }

    /// Queues a command; it starts at once when none is in flight.
    pub(super) fn send(&mut self, wear_packet: &[u8]) -> Result<Vec<Request>, Error> {
        self.queued.push_back(command_writes(wear_packet)?);
        Ok(match self.sending {
            Sending::Idle => self.start_next(),
            Sending::AwaitingReady(_) | Sending::AwaitingAccepted => Vec::new(),
        })
    }

    /// Notifications nothing waits for, and chunks that cannot join a transfer, are dropped.
    pub(super) fn hear(&mut self, characteristic: Characteristic, bytes: &[u8]) -> Heard {
        if characteristic == self.channel.commands {
            self.take_control(bytes)
        } else if characteristic == self.channel.replies {
            Self::take_transfer(&mut self.replies, characteristic, bytes).into_reply()
        } else {
            Self::take_transfer(&mut self.records, characteristic, bytes).into_record()
        }
    }

    fn take_control(&mut self, frame: &[u8]) -> Heard {
        match (std::mem::replace(&mut self.sending, Sending::Idle), frame) {
            (Sending::AwaitingReady(writes), frame) if frame == READY_FRAME => {
                self.sending = Sending::AwaitingAccepted;
                Heard {
                    requests: writes
                        .iter()
                        .map(|packet| write(self.channel.commands, packet))
                        .collect(),
                    ..Heard::default()
                }
            }
            (Sending::AwaitingAccepted, frame) if frame == RECEIVED_FRAME => Heard {
                requests: self.start_next(),
                command_accepted: true,
                ..Heard::default()
            },
            (sending, _) => {
                self.sending = sending;
                Heard::default()
            }
        }
    }

    fn start_next(&mut self) -> Vec<Request> {
        let Some(mut writes) = self.queued.pop_front() else {
            return Vec::new();
        };
        let header = writes.remove(0);
        self.sending = Sending::AwaitingReady(writes);
        vec![write(self.channel.commands, &header)]
    }

    fn take_transfer(
        receiver: &mut TransferReceiver,
        characteristic: Characteristic,
        bytes: &[u8],
    ) -> Received {
        match receiver.push(bytes) {
            Some(TransferEvent::HeaderReceived) => Received {
                requests: vec![write(characteristic, &READY_FRAME)],
                joined: None,
            },
            Some(TransferEvent::Complete(joined)) => Received {
                requests: vec![write(characteristic, &RECEIVED_FRAME)],
                joined: Some(joined),
            },
            Some(TransferEvent::PacketStored) | None => Received::default(),
        }
    }
}

#[derive(Default)]
struct Received {
    requests: Vec<Request>,
    joined: Option<Vec<u8>>,
}

impl Received {
    fn into_reply(self) -> Heard {
        Heard {
            requests: self.requests,
            reply: self.joined,
            ..Heard::default()
        }
    }

    fn into_record(self) -> Heard {
        Heard {
            requests: self.requests,
            record: self.joined,
            ..Heard::default()
        }
    }
}

fn write(characteristic: Characteristic, value: &[u8]) -> Request {
    Request::Write {
        characteristic,
        value: value.to_vec(),
        with_response: true,
    }
}

/// A count header, then 1-based indexed slices of the WearPacket; `writes[0]` is the header.
fn command_writes(wear_packet: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let chunks: Vec<&[u8]> = wear_packet.chunks(PACKET_SIZE - INDEX_LENGTH).collect();
    let packet_count = u8::try_from(chunks.len()).map_err(|_| Error::CommandTooLong {
        packets: chunks.len(),
    })?;
    let header = vec![0x00, 0x00, 0x00, 0x00, packet_count, 0x00];
    let packets = (1u16..).zip(chunks).map(|(index, chunk)| {
        let mut packet = index.to_le_bytes().to_vec();
        packet.extend_from_slice(chunk);
        packet
    });
    Ok(std::iter::once(header).chain(packets).collect())
}

#[derive(Debug, PartialEq, Eq)]
enum TransferEvent {
    HeaderReceived,
    PacketStored,
    Complete(Vec<u8>),
}

/// Joins a watch-to-phone transfer: `00 00 00 00 nn nn`, then packets `[index u16 LE][data]`.
#[derive(Debug, Default)]
struct TransferReceiver {
    packet_count: Option<u16>,
    packets: BTreeMap<u16, Vec<u8>>,
}

impl TransferReceiver {
    fn push(&mut self, bytes: &[u8]) -> Option<TransferEvent> {
        if bytes.len() == COUNT_HEADER_LENGTH && bytes.starts_with(&COUNT_HEADER_PREFIX) {
            self.packet_count = Some(u16::from_le_bytes([bytes[4], bytes[5]]));
            self.packets.clear();
            return Some(TransferEvent::HeaderReceived);
        }
        self.store(bytes)
    }

    fn store(&mut self, bytes: &[u8]) -> Option<TransferEvent> {
        let packet_count = self.packet_count?;
        let (index, data) = bytes.split_first_chunk::<INDEX_LENGTH>()?;
        let index = u16::from_le_bytes(*index);
        if index == 0 || index > packet_count {
            return None;
        }
        self.packets.insert(index, data.to_vec());
        if self.packets.len() < usize::from(packet_count) {
            return Some(TransferEvent::PacketStored);
        }
        self.packet_count = None;
        Some(TransferEvent::Complete(
            std::mem::take(&mut self.packets)
                .into_values()
                .flatten()
                .collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Uuid;

    const SERVICE: Uuid = Uuid(0x1618_6F00_0000_1000_8000_0080_7F9B_34FB);
    const fn on(prefix: u128) -> Characteristic {
        Characteristic {
            service: SERVICE,
            uuid: Uuid((prefix << 96) | 0x0000_0000_1000_8000_0080_7F9B_34FB),
        }
    }
    const REPLIES: Characteristic = on(0x1618_6F01);
    const COMMANDS: Characteristic = on(0x1618_6F02);
    const RECORDS: Characteristic = on(0x1618_6F03);
    const CHANNEL: WearChannel = WearChannel {
        replies: REPLIES,
        commands: COMMANDS,
        records: RECORDS,
    };

    fn link() -> WearLink {
        WearLink::new(CHANNEL)
    }

    fn heard(link: &mut WearLink, characteristic: Characteristic, bytes: &[u8]) -> Heard {
        link.hear(characteristic, bytes)
    }

    #[test]
    fn sends_a_short_command_as_a_header_and_one_packet() {
        assert_eq!(
            command_writes(&[0x08, 0x08]),
            Ok(vec![vec![0, 0, 0, 0, 1, 0], vec![1, 0, 0x08, 0x08]])
        );
    }

    #[test]
    fn cuts_a_long_command_into_18_byte_slices() {
        let command: Vec<u8> = (0..19).collect();

        assert_eq!(
            command_writes(&command).map(|writes| writes.iter().map(Vec::len).collect::<Vec<_>>()),
            Ok(vec![6, 20, 3])
        );
    }

    #[test]
    fn rejects_a_command_needing_more_than_255_packets() {
        assert_eq!(
            command_writes(&[0; 18 * 256]),
            Err(Error::CommandTooLong { packets: 256 })
        );
    }

    #[test]
    fn starts_a_command_with_its_count_header() {
        assert_eq!(
            link().send(&[0x08]),
            Ok(vec![write(COMMANDS, &[0, 0, 0, 0, 1, 0])])
        );
    }

    #[test]
    fn writes_the_packets_once_the_watch_is_ready() {
        let mut link = link();
        let _ = link.send(&[0x08]);

        assert_eq!(
            heard(&mut link, COMMANDS, &READY_FRAME).requests,
            vec![write(COMMANDS, &[1, 0, 0x08])]
        );
    }

    #[test]
    fn holds_a_second_command_until_the_watch_accepted_the_first() {
        let mut link = link();
        let _ = link.send(&[0x08]);

        assert_eq!(link.send(&[0x09]), Ok(Vec::new()));
    }

    #[test]
    fn starts_the_queued_command_when_the_watch_accepts_the_first() {
        let mut link = link();
        let _ = link.send(&[0x08]);
        let _ = link.send(&[0x09]);
        let _ = heard(&mut link, COMMANDS, &READY_FRAME);

        assert_eq!(
            heard(&mut link, COMMANDS, &RECEIVED_FRAME),
            Heard {
                requests: vec![write(COMMANDS, &[0, 0, 0, 0, 1, 0])],
                command_accepted: true,
                ..Heard::default()
            }
        );
    }

    #[test]
    fn is_idle_only_after_the_last_command_is_accepted() {
        let mut link = link();
        let _ = link.send(&[0x08]);
        let _ = heard(&mut link, COMMANDS, &READY_FRAME);
        let busy = link.is_idle();
        let _ = heard(&mut link, COMMANDS, &RECEIVED_FRAME);

        assert_eq!((busy, link.is_idle()), (false, true));
    }

    #[test]
    fn ignores_a_control_frame_no_command_waits_for() {
        let mut link = link();

        assert_eq!(
            heard(&mut link, COMMANDS, &RECEIVED_FRAME),
            Heard::default()
        );
    }

    #[test]
    fn answers_a_reply_header_with_the_ready_frame_on_6f01() {
        assert_eq!(
            heard(&mut link(), REPLIES, &[0, 0, 0, 0, 2, 0]).requests,
            vec![write(REPLIES, &READY_FRAME)]
        );
    }

    #[test]
    fn joins_reply_packets_in_index_order_and_confirms_on_6f01() {
        let mut link = link();
        let _ = heard(&mut link, REPLIES, &[0, 0, 0, 0, 2, 0]);
        let _ = heard(&mut link, REPLIES, &[2, 0, 0xCC]);

        assert_eq!(
            heard(&mut link, REPLIES, &[1, 0, 0xAA, 0xBB]),
            Heard {
                requests: vec![write(REPLIES, &RECEIVED_FRAME)],
                reply: Some(vec![0xAA, 0xBB, 0xCC]),
                ..Heard::default()
            }
        );
    }

    #[test]
    fn hands_over_a_record_transfer_and_confirms_on_6f03() {
        let mut link = link();
        let _ = heard(&mut link, RECORDS, &[0, 0, 0, 0, 1, 0]);

        assert_eq!(
            heard(&mut link, RECORDS, &[1, 0, 0x01, 0x00, 0x01, 0x00, 0x11]),
            Heard {
                requests: vec![write(RECORDS, &RECEIVED_FRAME)],
                record: Some(vec![0x01, 0x00, 0x01, 0x00, 0x11]),
                ..Heard::default()
            }
        );
    }

    #[test]
    fn drops_a_packet_that_arrives_before_any_header() {
        assert_eq!(heard(&mut link(), REPLIES, &[1, 0, 0xAA]), Heard::default());
    }

    #[test]
    fn drops_a_packet_whose_index_is_past_the_announced_count() {
        let mut link = link();
        let _ = heard(&mut link, REPLIES, &[0, 0, 0, 0, 1, 0]);

        assert_eq!(heard(&mut link, REPLIES, &[2, 0, 0xAA]), Heard::default());
    }
}
