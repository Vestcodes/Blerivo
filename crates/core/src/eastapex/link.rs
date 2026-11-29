use super::{Frame, FrameAssembler, PieceSize};
use crate::session::{Characteristic, Request, Uuid};

const DATA_SERVICE: Uuid = Uuid::short(0x8800);
const OTA_SERVICE: Uuid = Uuid::short(0x9900);
pub(super) const COMMANDS: Characteristic = Characteristic {
    service: DATA_SERVICE,
    uuid: Uuid::short(0x8801),
};
pub(super) const EVENTS: Characteristic = Characteristic {
    service: DATA_SERVICE,
    uuid: Uuid::short(0x8802),
};
pub(super) const HISTORY: Characteristic = Characteristic {
    service: DATA_SERVICE,
    uuid: Uuid::short(0x8803),
};
pub(super) const OTA_CONTROL: Characteristic = Characteristic {
    service: OTA_SERVICE,
    uuid: Uuid::short(0x9901),
};
/// The facts name no write type; the vendor writes each piece once the one before completes.
const WRITE_WITH_RESPONSE: bool = true;

/// Where a frame arrived: replies on 8801, watch events on 8802, the history upload on 8803.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Channel {
    Commands,
    Events,
    History,
}

/// How frames travel: cut into headerless pieces on the way out, joined per characteristic on the way in.
#[derive(Debug)]
pub(super) struct Link {
    piece_size: PieceSize,
    replies: FrameAssembler,
    events: FrameAssembler,
    history: FrameAssembler,
}

impl Link {
    pub(super) fn new() -> Self {
        Link {
            piece_size: PieceSize::BEFORE_MTU_REPORT,
            replies: FrameAssembler::default(),
            events: FrameAssembler::default(),
            history: FrameAssembler::default(),
        }
    }

    /// The watch's MTU report on 8802 sets the piece size of every later write.
    pub(super) fn resize(&mut self, piece_size: PieceSize) {
        self.piece_size = piece_size;
    }

    pub(super) fn command(&self, frame: &[u8]) -> Vec<Request> {
        self.writes(COMMANDS, frame)
    }

    pub(super) fn ack(&self, frame: &[u8]) -> Vec<Request> {
        self.writes(HISTORY, frame)
    }

    fn writes(&self, characteristic: Characteristic, frame: &[u8]) -> Vec<Request> {
        self.piece_size
            .pieces(frame)
            .map(|piece| Request::Write {
                characteristic,
                value: piece.to_vec(),
                with_response: WRITE_WITH_RESPONSE,
            })
            .collect()
    }

    /// The frames a notification completes; a piece that cannot start or finish a frame completes none.
    pub(super) fn receive(
        &mut self,
        characteristic: Characteristic,
        piece: &[u8],
    ) -> Vec<(Channel, Frame)> {
        let Some((channel, assembler)) = self.assembler(characteristic) else {
            return Vec::new();
        };
        let frames = assembler.push(piece).unwrap_or_default();
        frames.into_iter().map(|frame| (channel, frame)).collect()
    }

    fn assembler(
        &mut self,
        characteristic: Characteristic,
    ) -> Option<(Channel, &mut FrameAssembler)> {
        match characteristic {
            COMMANDS => Some((Channel::Commands, &mut self.replies)),
            EVENTS => Some((Channel::Events, &mut self.events)),
            HISTORY => Some((Channel::History, &mut self.history)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WATCH_INFO_READ: [u8; 8] = [0xEA, 0x04, 0x00, 0x02, 0x00, 0x08, 0x03, 0xEF];

    fn piece_lengths(requests: &[Request]) -> Vec<usize> {
        requests
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.len()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn writes_a_command_to_8801_with_response() {
        assert_eq!(
            Link::new().command(&WATCH_INFO_READ),
            vec![Request::Write {
                characteristic: COMMANDS,
                value: WATCH_INFO_READ.to_vec(),
                with_response: true,
            }]
        );
    }

    #[test]
    fn writes_an_ack_to_8803() {
        assert!(matches!(
            Link::new().ack(&WATCH_INFO_READ)[..],
            [Request::Write {
                characteristic: HISTORY,
                ..
            }]
        ));
    }

    #[test]
    fn cuts_a_frame_into_20_byte_pieces_before_the_mtu_report() {
        assert_eq!(
            piece_lengths(&Link::new().command(&[0; 45])),
            vec![20, 20, 5]
        );
    }

    #[test]
    fn cuts_later_frames_to_the_reported_piece_size() {
        let mut link = Link::new();
        link.resize(PieceSize::after_mtu_report(30).unwrap());

        assert_eq!(piece_lengths(&link.command(&[0; 45])), vec![27, 18]);
    }

    #[test]
    fn joins_pieces_per_characteristic() {
        let mut link = Link::new();
        let _ = link.receive(COMMANDS, &WATCH_INFO_READ[..3]);
        let _ = link.receive(EVENTS, &WATCH_INFO_READ[..3]);

        assert_eq!(
            link.receive(EVENTS, &WATCH_INFO_READ[3..]),
            vec![(
                Channel::Events,
                Frame {
                    command: 2,
                    payload: vec![0x08, 0x03]
                }
            )]
        );
    }

    #[test]
    fn tags_8803_frames_as_history() {
        let mut link = Link::new();

        assert!(matches!(
            link.receive(HISTORY, &WATCH_INFO_READ)[..],
            [(Channel::History, _)]
        ));
    }

    #[test]
    fn drops_a_piece_that_cannot_start_a_frame() {
        let mut link = Link::new();

        assert_eq!(link.receive(COMMANDS, &WATCH_INFO_READ[1..]), Vec::new());
    }

    #[test]
    fn ignores_a_notification_from_another_characteristic() {
        let mut link = Link::new();

        assert_eq!(link.receive(OTA_CONTROL, &WATCH_INFO_READ), Vec::new());
    }
}
