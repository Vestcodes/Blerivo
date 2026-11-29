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
