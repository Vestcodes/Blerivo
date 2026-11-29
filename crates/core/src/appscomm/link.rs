use super::Error;
use super::commands::{AckStatus, decode_ack};
use super::frame::{END_OF_COMMAND, Frame};
use crate::session::{Characteristic, Request};

const CHUNK_LENGTH: usize = 20;
const COMMAND_OFFSET: usize = 1;
const DATA_REPLY: u8 = 0x80;
const ACKNOWLEDGEMENT_COMMAND: u8 = 0x01;
const ACKNOWLEDGEMENT: u8 = 0x81;

/// How commands reach the watch: 20-byte writes to 8001, then 03 to 8002, one command in flight at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Link {
    commands: Characteristic,
    replies: Characteristic,
    in_flight: Option<u8>,
}

/// What the watch answered to the command in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reply<'a> {
    Data(&'a [u8]),
    Acknowledged,
}

impl Link {
    pub(super) fn new(commands: Characteristic, replies: Characteristic) -> Self {
        Link {
            commands,
            replies,
            in_flight: None,
        }
    }

    /// The facts list 8001 and 8002 as plain writes; the vendor leaves the write type to the watch.
    pub(super) fn request(&mut self, frame: &[u8]) -> Vec<Request> {
        self.in_flight = frame.get(COMMAND_OFFSET).copied();
        frame
            .chunks(CHUNK_LENGTH)
            .map(|chunk| write(self.commands, chunk))
            .chain([write(self.replies, &[END_OF_COMMAND])])
            .collect()
    }

    /// `None` when the frame answers another command.
    pub(super) fn reply<'a>(&self, frame: &'a Frame) -> Result<Option<Reply<'a>>, Error> {
        let Some(command) = self.in_flight else {
            return Ok(None);
        };
        if frame.command == command && frame.action == DATA_REPLY {
            return Ok(Some(Reply::Data(&frame.payload)));
        }
        if acknowledges(frame, command) {
            return acknowledged(command, decode_ack(&frame.payload)?.status).map(Some);
        }
        Ok(None)
    }
}

fn acknowledges(frame: &Frame, command: u8) -> bool {
    frame.command == ACKNOWLEDGEMENT_COMMAND
        && frame.action == ACKNOWLEDGEMENT
        && frame.payload.first() == Some(&command)
}

fn acknowledged(command: u8, status: AckStatus) -> Result<Reply<'static>, Error> {
    match status {
        AckStatus::Succeeded => Ok(Reply::Acknowledged),
        status => Err(Error::CommandFailed { command, status }),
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
    use crate::appscomm::{Request as Action, check_init_request, encode_frame};
    use crate::session::Uuid;

    const COMMANDS: Characteristic = Characteristic {
        service: Uuid::short(0x6006),
        uuid: Uuid::short(0x8001),
    };
    const REPLIES: Characteristic = Characteristic {
        service: Uuid::short(0x6006),
        uuid: Uuid::short(0x8002),
    };

    fn awaiting_init_state() -> Link {
        let mut link = Link::new(COMMANDS, REPLIES);
        let _ = link.request(&check_init_request());
        link
    }

    fn frame(command: u8, action: u8, payload: &[u8]) -> Frame {
        Frame {
            command,
            action,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn writes_the_frame_to_8001_then_the_end_marker_to_8002() {
        let mut link = Link::new(COMMANDS, REPLIES);

        assert_eq!(
            link.request(&check_init_request()),
            vec![
                write(COMMANDS, &[0x6F, 0x94, 0x70, 0x01, 0x00, 0x00, 0x8F]),
                write(REPLIES, &[0x03]),
            ]
        );
    }

    #[test]
    fn cuts_a_frame_into_20_byte_writes() {
        let Ok(frame) = encode_frame(0x30, Action::Set, &[0; 20]) else {
            panic!("expected a frame");
        };
        let requests = Link::new(COMMANDS, REPLIES).request(&frame);
        let lengths: Vec<_> = requests
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.len()),
                _ => None,
            })
            .collect();

        assert_eq!(lengths, vec![20, 6, 1]);
    }

    #[test]
    fn takes_the_data_reply_to_the_command_in_flight() {
        let reply = frame(0x94, 0x80, &[0x01]);

        assert_eq!(
            awaiting_init_state().reply(&reply),
            Ok(Some(Reply::Data(&[0x01])))
        );
    }

    #[test]
    fn takes_a_successful_ack_naming_the_command_in_flight() {
        let ack = frame(0x01, 0x81, &[0x94, 0x00]);

        assert_eq!(
            awaiting_init_state().reply(&ack),
            Ok(Some(Reply::Acknowledged))
        );
    }

    #[test]
    fn fails_on_an_ack_that_reports_the_command_failed() {
        let ack = frame(0x01, 0x81, &[0x94, 0x01]);

        assert_eq!(
            awaiting_init_state().reply(&ack),
            Err(Error::CommandFailed {
                command: 0x94,
                status: AckStatus::Failed
            })
        );
    }

    #[test]
    fn rejects_a_cut_ack_naming_the_command_in_flight() {
        let ack = frame(0x01, 0x81, &[0x94]);

        assert_eq!(
            awaiting_init_state().reply(&ack),
            Err(Error::UnexpectedPayloadLength {
                length: 1,
                expected: 2
            })
        );
    }

    #[test]
    fn ignores_the_data_reply_to_another_command() {
        let battery = frame(0x08, 0x80, &[0x57]);

        assert_eq!(awaiting_init_state().reply(&battery), Ok(None));
    }

    #[test]
    fn ignores_an_ack_naming_another_command() {
        let ack = frame(0x01, 0x81, &[0x04, 0x01]);

        assert_eq!(awaiting_init_state().reply(&ack), Ok(None));
    }

    #[test]
    fn ignores_a_frame_with_the_command_but_another_action() {
        let live = frame(0x94, 0x70, &[0x00]);

        assert_eq!(awaiting_init_state().reply(&live), Ok(None));
    }

    #[test]
    fn ignores_every_frame_before_the_first_request() {
        let reply = frame(0x94, 0x80, &[0x01]);

        assert_eq!(Link::new(COMMANDS, REPLIES).reply(&reply), Ok(None));
    }
}
