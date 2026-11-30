use super::{
    Error, LinkAssembler, Packet, PacketKind, WatchMessage, WatchMessageAssembler, decode_packet,
    decode_service_call, encode_link_frame, message_received_response, slice_kept_response,
};
use crate::session::{Characteristic, Request};

const PHONE: u8 = 0x00;
const FIRST_FRAME_ID: u8 = 1;
const FIRST_PACKET_ID: u8 = 0;
const SMALLEST_ATT_MTU: u16 = 23;
const STACK_WRITE_HEADROOM: u16 = 5;
const MESSAGE_FROM_WATCH: &[u8] = b"msg_send_ubjson";

/// What a notification brings the step that waits.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Inbound {
    /// The output of the phone call in flight.
    Reply(Vec<u8>),
    /// A message a watch app finished sending.
    AppMessage(WatchMessage),
}

/// Phone calls as link frames on the BLE write characteristic, and the watch's calls back, answered.
pub(super) struct Channel {
    commands: Characteristic,
    slice_length: usize,
    next_frame_id: u8,
    next_packet_id: u8,
    awaited_packet_id: Option<u8>,
    frames: LinkAssembler,
    messages: WatchMessageAssembler,
}

impl Channel {
    /// Slices of the MTU less 5, the stack's own cut; the facts don't say which MTU its BLE mode hands the stack.
    pub(super) fn new(commands: Characteristic, mtu: u16) -> Self {
        Channel {
            commands,
            slice_length: usize::from(mtu.max(SMALLEST_ATT_MTU) - STACK_WRITE_HEADROOM),
            next_frame_id: FIRST_FRAME_ID,
            next_packet_id: FIRST_PACKET_ID,
            awaited_packet_id: None,
            frames: LinkAssembler::default(),
            messages: WatchMessageAssembler::default(),
        }
    }

    /// Writes a call with the next packet id; only the reply repeating that id reaches the step.
    pub(super) fn call(
        &mut self,
        request: impl FnOnce(u8) -> Vec<u8>,
    ) -> Result<Vec<Request>, Error> {
        let packet_id = self.next_packet_id;
        self.next_packet_id = packet_id.wrapping_add(1);
        self.awaited_packet_id = Some(packet_id);
        self.write(&request(packet_id))
    }

    /// The writes that answer the watch's calls, then what the notification brings the step.
    pub(super) fn receive(&mut self, chunk: &[u8]) -> Result<(Vec<Request>, Vec<Inbound>), Error> {
        let mut answers = Vec::new();
        let mut inbound = Vec::new();
        for packet in self.packets(chunk) {
            match packet.kind {
                PacketKind::Response => inbound.extend(self.reply(packet)),
                PacketKind::Request => {
                    if let Some((answer, message)) = self.watch_message(&packet) {
                        answers.extend(self.write(&answer)?);
                        inbound.extend(message.map(Inbound::AppMessage));
                    }
                }
                PacketKind::Ack | PacketKind::Other(_) => {}
            }
        }
        Ok((answers, inbound))
    }

    /// Frames with a bad CRC or tail are dropped, as the vendor drops them; only packets for the phone stay.
    fn packets(&mut self, chunk: &[u8]) -> Vec<Packet> {
        self.frames
            .push(chunk)
            .into_iter()
            .filter_map(Result::ok)
            .filter_map(|frame| decode_packet(&frame.payload).ok())
            .filter(|packet| packet.destination == PHONE)
            .collect()
    }

    fn reply(&mut self, packet: Packet) -> Option<Inbound> {
        self.awaited_packet_id
            .take_if(|awaited| *awaited == packet.packet_id)
            .map(|_| Inbound::Reply(packet.body))
    }

    /// 205 once a `msg_send_ubjson` message is whole, 204 for an earlier slice or one that cannot be read.
    fn watch_message(&mut self, packet: &Packet) -> Option<(Vec<u8>, Option<WatchMessage>)> {
        let call = decode_service_call(&packet.body)
            .ok()
            .filter(|call| call.service == MESSAGE_FROM_WATCH)?;
        match self.messages.push(&call.input) {
            Ok(Some(message)) => Some((message_received_response(packet.packet_id), Some(message))),
            Ok(None) | Err(_) => Some((slice_kept_response(packet.packet_id), None)),
        }
    }

    fn write(&mut self, packet: &[u8]) -> Result<Vec<Request>, Error> {
        let frame = encode_link_frame(self.next_frame_id, packet)?;
        self.next_frame_id = self.next_frame_id.wrapping_add(1);
        Ok(frame
            .chunks(self.slice_length)
            .map(|slice| Request::Write {
                characteristic: self.commands,
                value: slice.to_vec(),
                with_response: false,
            })
            .collect())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::rt_thread::{Ubjson, encode_ubjson, link_up_request, ping_request};
    use crate::session::Uuid;
    use serde_json::json;

    const COMMANDS: Characteristic = Characteristic {
        service: Uuid::short(0x1101),
        uuid: Uuid::short(0xFF03),
    };
    const LINK_UP: [u8; 29] = [
        0xFC, 0x00, 0x1D, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x10, 0x66, 0x66, 0x69, 0x00, 0x01,
        0x81, 0x08, 0x00, 0x5F, 0x6C, 0x69, 0x6E, 0x6B, 0x5F, 0x75, 0x70, 0xBE, 0x69, 0xCF,
    ];
    const REPLY_TO_PACKET_0: [u8; 18] = [
        0xFC, 0x00, 0x12, 0x05, 0x00, 0x01, 0x01, 0x00, 0x00, 0x40, 0x04, 0x00, 0x00, 0x00, 0x00,
        0x8A, 0x3D, 0xCF,
    ];
    const BROADCAST_REPLY_TO_PACKET_0: [u8; 18] = [
        0xFC, 0x00, 0x12, 0x05, 0x00, 0x01, 0x01, 0xFF, 0x00, 0x40, 0x04, 0x00, 0x00, 0x00, 0x00,
        0x8E, 0x72, 0xCF,
    ];

    fn write(value: &[u8]) -> Request {
        Request::Write {
            characteristic: COMMANDS,
            value: value.to_vec(),
            with_response: false,
        }
    }

    fn written_lengths(requests: &[Request]) -> Vec<usize> {
        requests
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.len()),
                _ => None,
            })
            .collect()
    }

    fn calling_channel() -> Channel {
        let mut channel = Channel::new(COMMANDS, 512);
        let _ = channel.call(link_up_request);
        channel
    }

    pub(in crate::rt_thread) fn watch_slice(index: i64, total: i64, slice: &[u8]) -> Vec<u8> {
        encode_ubjson(&Ubjson::object(vec![
            ("from", Ubjson::String("com.realthread.Settings".to_owned())),
            ("to", Ubjson::String("phone".to_owned())),
            (
                "body",
                Ubjson::object(vec![
                    ("tag", Ubjson::String("message".to_owned())),
                    (
                        "content",
                        Ubjson::object(vec![
                            ("app", Ubjson::String("local.control".to_owned())),
                            ("total", Ubjson::Integer(total)),
                            ("index", Ubjson::Integer(index)),
                            ("msg", Ubjson::Bytes(slice.to_vec())),
                        ]),
                    ),
                ]),
            ),
        ]))
    }

    pub(in crate::rt_thread) fn watch_call(packet_id: u8, service: &[u8], input: &[u8]) -> Vec<u8> {
        let packet = [
            &[0x01, 0x01, 0x00, packet_id, 0x10],
            service,
            b"\x00\x01",
            input,
        ]
        .concat();
        encode_link_frame(0x09, &packet).expect("short frame")
    }

    const ACCOUNT_REPLY: &[u8] = b"SU4{\"data\": {\"state\": 0}, \"intent\": 20700, \"taskId\": 1}";

    #[test]
    fn writes_the_documented_first_frame_without_response() {
        assert_eq!(
            Channel::new(COMMANDS, 512).call(link_up_request),
            Ok(vec![write(&LINK_UP)])
        );
    }

    #[test]
    fn numbers_the_next_call_with_the_next_frame_and_packet_ids() {
        let mut channel = calling_channel();

        assert_eq!(
            channel
                .call(ping_request)
                .map(|requests| match &requests[0] {
                    Request::Write { value, .. } => (value[3], value[8]),
                    _ => (0, 0),
                }),
            Ok((0x02, 0x01))
        );
    }

    #[test]
    fn wraps_the_frame_id_from_255_to_0() {
        let mut channel = Channel::new(COMMANDS, 512);
        for _ in 0..255 {
            let _ = channel.call(ping_request);
        }

        assert_eq!(channel.next_frame_id, 0);
    }

    #[test]
    fn cuts_a_frame_into_slices_of_the_mtu_less_5() {
        let mut channel = Channel::new(COMMANDS, 23);

        assert_eq!(
            channel
                .call(link_up_request)
                .map(|requests| written_lengths(&requests)),
            Ok(vec![18, 11])
        );
    }

    #[test]
    fn keeps_slices_of_the_smallest_mtu_when_told_less() {
        let mut channel = Channel::new(COMMANDS, 10);

        assert_eq!(
            channel
                .call(link_up_request)
                .map(|requests| written_lengths(&requests)),
            Ok(vec![18, 11])
        );
    }

    #[test]
    fn hands_over_the_reply_that_repeats_the_packet_id_of_the_call() {
        assert_eq!(
            calling_channel().receive(&REPLY_TO_PACKET_0),
            Ok((Vec::new(), vec![Inbound::Reply(vec![0x04, 0, 0, 0, 0])]))
        );
    }

    #[test]
    fn ignores_a_reply_to_another_packet() {
        let mut channel = calling_channel();
        let _ = channel.call(ping_request);

        assert_eq!(
            channel.receive(&REPLY_TO_PACKET_0),
            Ok((Vec::new(), Vec::new()))
        );
    }

    #[test]
    fn hands_over_a_reply_only_once() {
        let mut channel = calling_channel();
        let _ = channel.receive(&REPLY_TO_PACKET_0);

        assert_eq!(
            channel.receive(&REPLY_TO_PACKET_0),
            Ok((Vec::new(), Vec::new()))
        );
    }

    #[test]
    fn ignores_a_packet_not_addressed_to_the_phone() {
        assert_eq!(
            calling_channel().receive(&BROADCAST_REPLY_TO_PACKET_0),
            Ok((Vec::new(), Vec::new()))
        );
    }

    #[test]
    fn answers_a_whole_watch_message_with_205_and_hands_it_over() {
        let input = watch_slice(55, 55, ACCOUNT_REPLY);
        let received = calling_channel().receive(&watch_call(0x21, MESSAGE_FROM_WATCH, &input));

        assert_eq!(
            received,
            Ok((
                vec![write(&[
                    0xFC, 0x00, 0x0E, 0x02, 0x00, 0x01, 0x00, 0x01, 0x21, 0x40, 0xCD, 0xCC, 0x1D,
                    0xCF
                ])],
                vec![Inbound::AppMessage(WatchMessage {
                    intent: 20_700,
                    task_id: 1,
                    data: json!({"state": 0})
                })]
            ))
        );
    }

    #[test]
    fn answers_an_earlier_slice_with_204() {
        let input = watch_slice(20, 55, &ACCOUNT_REPLY[..20]);
        let received = calling_channel().receive(&watch_call(0x21, MESSAGE_FROM_WATCH, &input));

        assert_eq!(
            received,
            Ok((
                vec![write(&[
                    0xFC, 0x00, 0x0E, 0x02, 0x00, 0x01, 0x00, 0x01, 0x21, 0x40, 0xCC, 0x0C, 0xDC,
                    0xCF
                ])],
                Vec::new()
            ))
        );
    }

    #[test]
    fn answers_an_unreadable_watch_message_with_204() {
        let received = calling_channel().receive(&watch_call(0x21, MESSAGE_FROM_WATCH, b"{}"));

        assert_eq!(
            received.map(|(answers, inbound)| (written_lengths(&answers), inbound)),
            Ok((vec![14], Vec::new()))
        );
    }

    #[test]
    fn leaves_calls_to_other_phone_services_unanswered() {
        assert_eq!(
            calling_channel().receive(&watch_call(0x21, b"exec_py_patch", b"")),
            Ok((Vec::new(), Vec::new()))
        );
    }
}
