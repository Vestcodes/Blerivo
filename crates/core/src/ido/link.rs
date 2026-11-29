use super::{
    LONG_FRAME_WRITE_LENGTH, LongFrame, LongFrameAssembler, ShortFrame, WriteCharacteristic,
    decode_short_frame, is_long_frame_chunk,
};
use crate::session::{Characteristic, Request, Uuid};

const SERVICE: u16 = 0x0AF0;
pub(super) const COMMANDS: u16 = WriteCharacteristic::Commands as u16;
pub(super) const NOTIFY: u16 = 0x0AF7;
pub(super) const HEALTH_NOTIFY: u16 = 0x0AF2;

pub(super) const fn characteristic(uuid: u16) -> Characteristic {
    Characteristic {
        service: Uuid::short(SERVICE),
        uuid: Uuid::short(uuid),
    }
}

/// A short frame is one write; the vendor app writes every frame to 0AF6 with response.
pub(super) fn write(frame: Vec<u8>) -> Request {
    Request::Write {
        characteristic: characteristic(COMMANDS),
        value: frame,
        with_response: true,
    }
}

/// A long frame goes out in `33` chunks of 20 bytes, as the vendor app never raises the MTU.
pub(super) fn write_long(frame: &LongFrame) -> Vec<Request> {
    frame
        .writes(LONG_FRAME_WRITE_LENGTH)
        .expect("session requests fit a long frame")
        .into_iter()
        .map(write)
        .collect()
}

pub(super) enum Reply {
    Short(ShortFrame),
    Long(LongFrame),
}

/// Joins notifications into frames: `33` chunks into long frames, any other notification is a short frame.
#[derive(Debug, Default)]
pub(super) struct Replies {
    long_frames: LongFrameAssembler,
}

impl Replies {
    /// A chunk that does not complete a long frame, or cannot start one, is no reply yet.
    pub(super) fn push(&mut self, notification: &[u8]) -> Option<Reply> {
        if is_long_frame_chunk(notification) {
            self.long_frames
                .push(notification)
                .ok()
                .flatten()
                .map(Reply::Long)
        } else {
            Some(Reply::Short(decode_short_frame(notification)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_a_long_frame_into_20_byte_chunks() {
        let frame = LongFrame {
            command: 0x0004,
            sequence: 3,
            payload: vec![0; 10],
        };
        let lengths: Vec<usize> = write_long(&frame)
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.len()),
                _ => None,
            })
            .collect();

        assert_eq!(lengths, vec![20, 5]);
    }

    #[test]
    fn drops_a_33_chunk_that_starts_no_frame() {
        let mut replies = Replies::default();

        assert!(replies.push(&[0x33, 0x00, 0x01]).is_none());
    }
}
