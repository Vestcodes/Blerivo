use super::frame::{Frame, ack_frame};
use crate::session::{Characteristic, Request};

const ATT_HEADER_LENGTH: u16 = 3;
const SMALLEST_CHUNK_LENGTH: usize = 20;

/// How frames reach 6E400002: MTU-3 chunks written with response, one request at a time until its reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Link {
    commands: Characteristic,
    chunk_length: usize,
    awaiting: Vec<u8>,
}

impl Link {
    pub(super) fn new(commands: Characteristic, mtu: u16) -> Self {
        let payload_length = usize::from(mtu.saturating_sub(ATT_HEADER_LENGTH));
        Link {
            commands,
            chunk_length: payload_length.max(SMALLEST_CHUNK_LENGTH),
            awaiting: Vec::new(),
        }
    }

    /// Writes `frame` and waits for the watch to answer it.
    pub(super) fn request(&mut self, frame: Vec<u8>) -> Vec<Request> {
        let writes = self.write(&frame);
        self.awaiting = frame;
        writes
    }

    /// The empty frame the vendor answers a push with, outside the request queue.
    pub(super) fn acknowledge(&self, push: &Frame) -> Vec<Request> {
        self.write(&ack_frame(push.command, push.key, push.key_flag))
    }

    pub(super) fn is_answered_by(&self, frame: &Frame) -> bool {
        frame.answers(&self.awaiting)
    }

    fn write(&self, frame: &[u8]) -> Vec<Request> {
        frame
            .chunks(self.chunk_length)
            .map(|chunk| Request::Write {
                characteristic: self.commands,
                value: chunk.to_vec(),
                with_response: true,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Uuid;
    use crate::sma::{KeyFlag, decode_frame, request_frame};

    const COMMANDS: Characteristic = Characteristic {
        service: Uuid(0x6E40_0001_B5A3_F393_E0A9_E50E_24DC_CA9E),
        uuid: Uuid(0x6E40_0002_B5A3_F393_E0A9_E50E_24DC_CA9E),
    };
    const BATTERY_READ: [u8; 9] = [0xAB, 0x01, 0x00, 0x03, 0xFC, 0xA0, 0x02, 0x03, 0x10];

    fn chunk_lengths(requests: &[Request]) -> Vec<usize> {
        requests
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.len()),
                _ => None,
            })
            .collect()
    }

    fn reply_to(request: &[u8]) -> Frame {
        let mut reply = request.to_vec();
        reply[1] = 0x11;
        decode_frame(&reply).unwrap()
    }

    #[test]
    fn writes_a_frame_with_response() {
        assert_eq!(
            Link::new(COMMANDS, 512).request(BATTERY_READ.to_vec()),
            vec![Request::Write {
                characteristic: COMMANDS,
                value: BATTERY_READ.to_vec(),
                with_response: true,
            }]
        );
    }

    #[test]
    fn cuts_a_frame_into_pieces_of_the_mtu_less_3() {
        let frame = request_frame(0x05, 0x03, KeyFlag::Read, &[0; 25]).unwrap();

        assert_eq!(
            chunk_lengths(&Link::new(COMMANDS, 30).request(frame)),
            vec![27, 7]
        );
    }

    #[test]
    fn keeps_20_byte_pieces_below_the_smallest_mtu() {
        let frame = request_frame(0x05, 0x03, KeyFlag::Read, &[0; 25]).unwrap();

        assert_eq!(
            chunk_lengths(&Link::new(COMMANDS, 0).request(frame)),
            vec![20, 14]
        );
    }

    #[test]
    fn waits_for_the_reply_to_the_last_request() {
        let mut link = Link::new(COMMANDS, 512);
        let _ = link.request(BATTERY_READ.to_vec());

        assert!(link.is_answered_by(&reply_to(&BATTERY_READ)));
    }
}
