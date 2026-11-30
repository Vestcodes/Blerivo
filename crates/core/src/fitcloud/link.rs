use std::collections::VecDeque;

use super::{
    BatchSize, DataFrame, Error, FrameReceiver, Packet, Plain, Received, SequenceId, SessionKey,
    ack_frame, decode_packets, frame_writes,
};
use crate::session::{Characteristic, Request, Uuid};

const DATA_SERVICE: Uuid = Uuid(0x0000_01FF_3C17_D293_8E48_14FE_2E4D_A212);
pub(super) const COMMANDS: Characteristic = Characteristic {
    service: DATA_SERVICE,
    uuid: Uuid::short(0xFF02),
};
pub(super) const REPLIES: Characteristic = Characteristic {
    service: DATA_SERVICE,
    uuid: Uuid::short(0xFF03),
};
const FIRST_SEQUENCE: SequenceId = SequenceId(1);
const MOST_ATTEMPTS: u8 = 3;
/// The plain header of the 9-byte 05/08 frame that ends a raw history stream: magic, no flags, length 9.
pub(super) const HISTORY_STREAM_END_HEADER: [u8; 4] = [0xAB, 0x00, 0x00, 0x09];
/// The plain header of the 15-byte 05/41 frame that ends a raw live ECG: magic, no flags, length 15.
pub(super) const LIVE_ECG_END_HEADER: [u8; 4] = [0xAB, 0x00, 0x00, 0x0F];

/// The FF02/FF03 transport: one phone frame at a time until the watch acknowledges it, and an acknowledgement for
/// every watch frame.
pub(super) struct Link {
    key: SessionKey,
    batch: BatchSize,
    receiver: FrameReceiver,
    encrypted: bool,
    next_sequence: SequenceId,
    waiting: VecDeque<Vec<u8>>,
    in_flight: Option<InFlight>,
}

struct InFlight {
    sequence: SequenceId,
    packet: Vec<u8>,
    attempts: u8,
}

/// What a notification brings: the writes it calls for and the packets of a completed watch frame.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Inbound {
    pub(super) requests: Vec<Request>,
    pub(super) packets: Vec<Packet>,
}

impl Inbound {
    fn requesting(requests: Vec<Request>) -> Self {
        Inbound {
            requests,
            ..Inbound::default()
        }
    }
}

impl Link {
    pub(super) fn new(key: SessionKey) -> Self {
        Link {
            key,
            batch: BatchSize::DEFAULT,
            receiver: FrameReceiver::default(),
            encrypted: false,
            next_sequence: FIRST_SEQUENCE,
            waiting: VecDeque::new(),
            in_flight: None,
        }
    }

    pub(super) fn after_mtu_exchange(&mut self, mtu: u16) {
        self.batch = BatchSize::for_mtu(mtu);
    }

    /// Queues packets; the first goes out at once unless a frame still awaits its acknowledgement.
    pub(super) fn send(&mut self, packets: Vec<Vec<u8>>) -> Result<Vec<Request>, Error> {
        self.waiting.extend(packets);
        self.send_next()
    }

    pub(super) fn is_idle(&self) -> bool {
        self.in_flight.is_none() && self.waiting.is_empty()
    }

    /// While the watch streams raw, a notification is stream data unless it continues a frame or opens the
    /// frame that ends the stream.
    pub(super) fn is_raw_data(&self, notification: &[u8], end_header: [u8; 4]) -> bool {
        !self.receiver.is_assembling() && !notification.starts_with(&end_header)
    }

    /// A notification that does not complete a valid frame is dropped.
    pub(super) fn receive(&mut self, notification: &[u8]) -> Result<Inbound, Error> {
        match self.receiver.push(&self.key, notification) {
            Ok(Some(Received::Ack(sequence))) => {
                self.acknowledged(sequence).map(Inbound::requesting)
            }
            Ok(Some(Received::Rejected(sequence))) => {
                self.rejected(sequence).map(Inbound::requesting)
            }
            Ok(Some(Received::Data(frame))) => Ok(self.take_data(frame)),
            Ok(None) | Err(_) => Ok(Inbound::default()),
        }
    }

    fn send_next(&mut self) -> Result<Vec<Request>, Error> {
        if self.in_flight.is_some() {
            return Ok(Vec::new());
        }
        let Some(packet) = self.waiting.pop_front() else {
            return Ok(Vec::new());
        };
        let sequence = self.next_sequence;
        self.next_sequence = SequenceId(sequence.0.wrapping_add(1));
        let requests = self.transmit(sequence, &packet)?;
        self.in_flight = Some(InFlight {
            sequence,
            packet,
            attempts: 1,
        });
        Ok(requests)
    }

    /// An acknowledgement of any other frame is not the one the phone waits for.
    fn acknowledged(&mut self, sequence: SequenceId) -> Result<Vec<Request>, Error> {
        match self.in_flight.take_if(|frame| frame.sequence == sequence) {
            Some(_) => self.send_next(),
            None => Ok(Vec::new()),
        }
    }

    /// The phone resends a refused frame under the same sequence id, sending it at most three times.
    fn rejected(&mut self, sequence: SequenceId) -> Result<Vec<Request>, Error> {
        let Some(frame) = self
            .in_flight
            .as_mut()
            .filter(|frame| frame.sequence == sequence)
        else {
            return Ok(Vec::new());
        };
        if frame.attempts == MOST_ATTEMPTS {
            return Err(Error::FrameRefused {
                sequence: sequence.0,
            });
        }
        frame.attempts += 1;
        let packet = frame.packet.clone();
        self.transmit(sequence, &packet)
    }

    fn transmit(&self, sequence: SequenceId, packet: &[u8]) -> Result<Vec<Request>, Error> {
        Ok(self
            .frame_writes(sequence, packet)?
            .into_iter()
            .map(write)
            .collect())
    }

    fn frame_writes(&self, sequence: SequenceId, packet: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
        if self.encrypted {
            return frame_writes(&self.key, sequence, packet, self.batch);
        }
        frame_writes(&Plain, sequence, packet, self.batch)
    }

    /// Encryption follows the flag of the last watch frame, its own acknowledgement included.
    fn take_data(&mut self, frame: DataFrame) -> Inbound {
        self.encrypted = frame.encrypted;
        Inbound {
            requests: vec![write(self.acknowledgement(frame.sequence))],
            packets: decode_packets(&frame.payload).unwrap_or_default(),
        }
    }

    fn acknowledgement(&self, sequence: SequenceId) -> Vec<u8> {
        if self.encrypted {
            return ack_frame(&self.key, sequence);
        }
        ack_frame(&Plain, sequence)
    }
}

/// FF02 takes the default write type, with response.
fn write(value: Vec<u8>) -> Request {
    Request::Write {
        characteristic: COMMANDS,
        value,
        with_response: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fitcloud::{MacAddress, UserId, battery_request};

    const PLAIN_BATTERY_REPLY: &str = "ab0000086a02000502001c000300015a";
    const ENCRYPTED_BATTERY_REPLY: &str = "ab4000086a020005af0ad0c13d7b8360";
    const BATTERY_REPLY: [u8; 8] = [0x02, 0x00, 0x1C, 0x00, 0x03, 0x00, 0x01, 0x5A];

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn link() -> Link {
        let address = MacAddress([0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]);
        Link::new(SessionKey::new(&UserId::new("noise-user-1234"), address))
    }

    const RAW_STREAM_END_FRAME: &str = "ab00000994c6000a05000800040000000e";

    #[test]
    fn takes_a_notification_as_raw_stream_data() {
        assert!(link().is_raw_data(&hex("0003357d01fe0004"), HISTORY_STREAM_END_HEADER));
    }

    #[test]
    fn takes_the_plain_frame_that_ends_a_raw_stream_as_no_raw_data() {
        assert!(!link().is_raw_data(&hex(RAW_STREAM_END_FRAME), HISTORY_STREAM_END_HEADER));
    }

    #[test]
    fn keeps_the_rest_of_a_split_frame_out_of_the_raw_stream() {
        let mut link = link();
        let (header, payload) = RAW_STREAM_END_FRAME.split_at(16);
        let _ = link.receive(&hex(header));

        assert!(!link.is_raw_data(&hex(payload), HISTORY_STREAM_END_HEADER));
    }

    fn watch_ack(flags: u8, sequence: u8) -> Vec<u8> {
        vec![0xAB, flags, 0, 0, 0, 0, 0, sequence]
    }

    fn writes(text: &[&str]) -> Vec<Request> {
        text.iter().map(|value| write(hex(value))).collect()
    }

    fn link_with_one_battery_query_in_flight() -> Link {
        let mut link = link();
        let _ = link.send(vec![battery_request()]);
        link
    }

    #[test]
    fn writes_the_first_packet_with_response_as_frame_1() {
        assert_eq!(
            link().send(vec![battery_request()]),
            Ok(writes(&["ab000005c709000102001b0000"]))
        );
    }

    #[test]
    fn holds_a_packet_until_the_frame_before_it_is_acknowledged() {
        let mut link = link_with_one_battery_query_in_flight();

        assert_eq!(link.send(vec![battery_request()]), Ok(Vec::new()));
    }

    #[test]
    fn sends_the_next_packet_as_frame_2_once_frame_1_is_acknowledged() {
        let mut link = link();
        let _ = link.send(vec![battery_request(), battery_request()]);

        assert_eq!(
            link.receive(&watch_ack(0x10, 1)),
            Ok(Inbound::requesting(writes(&["ab000005c709000202001b0000"])))
        );
    }

    #[test]
    fn falls_idle_once_the_last_frame_is_acknowledged() {
        let mut link = link_with_one_battery_query_in_flight();
        let _ = link.receive(&watch_ack(0x10, 1));

        assert!(link.is_idle());
    }

    #[test]
    fn ignores_an_acknowledgement_of_another_frame() {
        let mut link = link_with_one_battery_query_in_flight();
        let _ = link.receive(&watch_ack(0x10, 2));

        assert!(!link.is_idle());
    }

    #[test]
    fn resends_a_refused_frame_under_the_same_sequence_id() {
        let mut link = link_with_one_battery_query_in_flight();

        assert_eq!(
            link.receive(&watch_ack(0x30, 1)),
            Ok(Inbound::requesting(writes(&["ab000005c709000102001b0000"])))
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_a_frame_three_times() {
        let mut link = link_with_one_battery_query_in_flight();
        let _ = link.receive(&watch_ack(0x30, 1));
        let _ = link.receive(&watch_ack(0x30, 1));

        assert_eq!(
            link.receive(&watch_ack(0x30, 1)),
            Err(Error::FrameRefused { sequence: 1 })
        );
    }

    #[test]
    fn acknowledges_a_watch_frame_and_hands_over_its_packets() {
        assert_eq!(
            link().receive(&hex(PLAIN_BATTERY_REPLY)),
            Ok(Inbound {
                requests: writes(&["ab10000000000005"]),
                packets: decode_packets(&BATTERY_REPLY).unwrap(),
            })
        );
    }

    #[test]
    fn flags_the_acknowledgement_of_an_encrypted_watch_frame_0x50() {
        let inbound = link().receive(&hex(ENCRYPTED_BATTERY_REPLY));

        assert_eq!(
            inbound.map(|inbound| inbound.requests),
            Ok(writes(&["ab50000000000005"]))
        );
    }

    #[test]
    fn encrypts_once_the_watch_sends_an_encrypted_frame() {
        let mut link = link();
        let _ = link.receive(&hex(ENCRYPTED_BATTERY_REPLY));

        assert_eq!(
            link.send(vec![battery_request()]),
            Ok(writes(&["ab400005c709000159cca149b6"]))
        );
    }

    #[test]
    fn returns_to_plain_after_a_plain_watch_frame() {
        let mut link = link();
        let _ = link.receive(&hex(ENCRYPTED_BATTERY_REPLY));
        let _ = link.receive(&hex(PLAIN_BATTERY_REPLY));

        assert_eq!(
            link.send(vec![battery_request()]),
            Ok(writes(&["ab000005c709000102001b0000"]))
        );
    }

    #[test]
    fn drops_a_notification_that_starts_no_frame() {
        assert_eq!(link().receive(&[0x02, 0x00]), Ok(Inbound::default()));
    }

    #[test]
    fn writes_a_whole_frame_at_once_after_a_large_mtu() {
        let mut link = link();
        link.after_mtu_exchange(247);

        assert_eq!(
            link.send(vec![vec![0; 30]]).map(|requests| requests.len()),
            Ok(1)
        );
    }
}
