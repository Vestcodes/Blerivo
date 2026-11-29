use super::{
    LongFrame, LongFrameAssembler, ShortFrame, WriteCharacteristic, decode_short_frame,
    is_long_frame_chunk,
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

#[derive(Debug, PartialEq, Eq)]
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
    fn joins_33_chunks_into_one_long_frame() {
        let mut replies = Replies::default();
        let _ = replies.push(&[0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x05, 0x00]);

        assert_eq!(
            replies.push(&[0x33, 0x02, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0xBB, 0x69]),
            Some(Reply::Long(LongFrame {
                command: 0x0005,
                sequence: 2,
                payload: vec![0x00, 0x10, 0x00, 0x00, 0x00],
            }))
        );
    }

    #[test]
    fn drops_a_33_chunk_that_starts_no_frame() {
        let mut replies = Replies::default();

        assert!(replies.push(&[0x33, 0x00, 0x01]).is_none());
    }

    #[test]
    fn reads_any_other_notification_as_a_short_frame() {
        let mut replies = Replies::default();

        assert_eq!(
            replies.push(&[0x04, 0x01]),
            Some(Reply::Short(decode_short_frame(&[0x04, 0x01])))
        );
    }
}
