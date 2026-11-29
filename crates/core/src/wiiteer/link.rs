use crate::session::{Characteristic, Request};

const QUEUE_DELAY_MS: u32 = 800;
const UNANSWERED_HOLD_MS: u32 = 2_000;

/// How frames reach 1215: whole, one at a time, each after the vendor queue's 800 ms delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Link {
    commands: Characteristic,
}

impl Link {
    pub(super) fn new(commands: Characteristic) -> Self {
        Link { commands }
    }

    /// The facts leave 1215's write type open; a write with response lets the phone long-write a frame past the MTU.
    pub(super) fn send(&self, frame: Vec<u8>) -> Vec<Request> {
        vec![
            Request::Pause {
                milliseconds: QUEUE_DELAY_MS,
            },
            Request::Write {
                characteristic: self.commands,
                value: frame,
                with_response: true,
            },
        ]
    }

    /// No reply releases the vendor queue after this frame, so it holds until 2 s pass.
    pub(super) fn send_unanswered(&self, frame: Vec<u8>) -> Vec<Request> {
        let mut requests = self.send(frame);
        requests.push(Request::Pause {
            milliseconds: UNANSWERED_HOLD_MS,
        });
        requests
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Uuid;

    const COMMANDS: Characteristic = Characteristic {
        service: Uuid(0x0000_1214_BDA5_4672_84FF_AB1F_98E3_49B6),
        uuid: Uuid(0x0000_1215_BDA5_4672_84FF_AB1F_98E3_49B6),
    };
    const BATTERY_REQUEST: [u8; 6] = [0x00, 0x02, 0x12, 0x00, 0xBF, 0x37];

    fn write() -> Request {
        Request::Write {
            characteristic: COMMANDS,
            value: BATTERY_REQUEST.to_vec(),
            with_response: true,
        }
    }

    #[test]
    fn waits_800_ms_then_writes_the_whole_frame_with_response() {
        assert_eq!(
            Link::new(COMMANDS).send(BATTERY_REQUEST.to_vec()),
            vec![Request::Pause { milliseconds: 800 }, write()]
        );
    }

    #[test]
    fn holds_2_s_after_a_frame_no_reply_releases() {
        assert_eq!(
            Link::new(COMMANDS).send_unanswered(BATTERY_REQUEST.to_vec()),
            vec![
                Request::Pause { milliseconds: 800 },
                write(),
                Request::Pause {
                    milliseconds: 2_000
                },
            ]
        );
    }
}
