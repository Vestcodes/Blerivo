use std::collections::VecDeque;

use crate::session::{Characteristic, Request};

const CHUNK_LENGTH: usize = 20;
const CHUNK_INTERVAL_MS: u32 = 20;

/// When the vendor queue writes the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pacing {
    /// On 0002 every frame follows the one before.
    Timed,
    /// On 2002 a frame waits for the watch's device answer to the one before.
    DeviceAnswers,
}

/// The AB channel: frames in 20-byte chunks, written with response 20 ms apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Link {
    commands: Characteristic,
    replies: Characteristic,
    pacing: Pacing,
    held: VecDeque<Vec<u8>>,
}

impl Link {
    pub(super) fn new(commands: Characteristic, replies: Characteristic, pacing: Pacing) -> Self {
        Link {
            commands,
            replies,
            pacing,
            held: VecDeque::new(),
        }
    }

    pub(super) fn hears(&self, characteristic: Characteristic) -> bool {
        characteristic == self.replies
    }

    pub(super) fn send(&self, frame: &[u8]) -> Vec<Request> {
        frame
            .chunks(CHUNK_LENGTH)
            .flat_map(|chunk| {
                let write = Request::Write {
                    characteristic: self.commands,
                    value: chunk.to_vec(),
                    with_response: true,
                };
                let interval = Request::Pause {
                    milliseconds: CHUNK_INTERVAL_MS,
                };
                [write, interval]
            })
            .collect()
    }

    /// Writes the first frame now, its turn opened by the reply the session waited for, and the rest as paced.
    pub(super) fn send_in_turn(&mut self, frames: Vec<Vec<u8>>) -> Vec<Request> {
        match self.pacing {
            Pacing::Timed => frames.iter().flat_map(|frame| self.send(frame)).collect(),
            Pacing::DeviceAnswers => {
                let mut frames = frames.into_iter();
                let first = frames.next();
                self.held.extend(frames);
                first.map(|frame| self.send(&frame)).unwrap_or_default()
            }
        }
    }

    /// A device answer frees the next held frame.
    pub(super) fn answered(&mut self) -> Vec<Request> {
        self.held
            .pop_front()
            .map(|frame| self.send(&frame))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Uuid;

    const COMMANDS: Characteristic = Characteristic {
        service: Uuid::short(0x2001),
        uuid: Uuid::short(0x2002),
    };
    const REPLIES: Characteristic = Characteristic {
        service: Uuid::short(0x2001),
        uuid: Uuid::short(0x2003),
    };
    const FIRST: [u8; 3] = [0xAB, 0x00, 0x01];
    const SECOND: [u8; 3] = [0xAB, 0x00, 0x02];

    fn write(value: &[u8]) -> Request {
        Request::Write {
            characteristic: COMMANDS,
            value: value.to_vec(),
            with_response: true,
        }
    }

    fn interval() -> Request {
        Request::Pause { milliseconds: 20 }
    }

    #[test]
    fn writes_each_20_byte_chunk_with_response_then_waits_20_ms() {
        let frame: Vec<u8> = (0..25).collect();

        assert_eq!(
            Link::new(COMMANDS, REPLIES, Pacing::Timed).send(&frame),
            vec![
                write(&frame[..20]),
                interval(),
                write(&frame[20..]),
                interval()
            ]
        );
    }

    #[test]
    fn frees_one_held_frame_per_device_answer() {
        let mut link = Link::new(COMMANDS, REPLIES, Pacing::DeviceAnswers);
        let _ = link.send_in_turn(vec![FIRST.to_vec(), SECOND.to_vec()]);

        assert_eq!(
            [link.answered(), link.answered()],
            [vec![write(&SECOND), interval()], vec![]]
        );
    }
}
