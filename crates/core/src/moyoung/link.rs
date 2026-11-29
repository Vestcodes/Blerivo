use super::frame::{decode_frame, mark_after_mtu_exchange};
use crate::session::{Characteristic, Request};

const PRE_EXCHANGE_CHUNK_LENGTH: usize = 20;
const ATT_HEADER_LENGTH: u16 = 3;
const CHUNK_ALIGNMENT: usize = 4;
const DEFAULT_PAUSE_MS: u32 = 200;
const SHORT_PAUSE_MS: u32 = 50;
const LONG_PAUSE_MS: u32 = 500;
const LEGACY_HISTORY_PAUSE_MS: u32 = 1_000;
const SHORT_PAUSE_COMMAND: u8 = 0x67;
const LONG_PAUSE_COMMANDS: [u8; 8] = [0x11, 0x12, 0x34, 0x35, 0x36, 0x37, 0x3B, 0x3C];
const LEGACY_HISTORY_COMMAND: u8 = 0x33;

/// How frames reach FEE2: the chunk length, the write type and the vendor queue's pause after each frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Link {
    commands: Characteristic,
    chunk_length: usize,
    with_response: bool,
}

impl Link {
    pub(super) fn new(commands: Characteristic) -> Self {
        Link {
            commands,
            chunk_length: PRE_EXCHANGE_CHUNK_LENGTH,
            with_response: true,
        }
    }

    /// V1 watches skip the MTU exchange and take writes without response.
    pub(super) fn without_response(self) -> Self {
        Link {
            with_response: false,
            ..self
        }
    }

    /// The MTU less the ATT header, rounded down to whole 4-byte words, never below the 20 bytes every link carries.
    pub(super) fn after_mtu_exchange(self, mtu: u16) -> Self {
        let payload_length = usize::from(mtu.saturating_sub(ATT_HEADER_LENGTH));
        let aligned_length = payload_length - payload_length % CHUNK_ALIGNMENT;
        Link {
            chunk_length: aligned_length.max(PRE_EXCHANGE_CHUNK_LENGTH),
            ..self
        }
    }

    pub(super) fn send(&self, frame: Vec<u8>) -> Vec<Request> {
        let pause = Request::Pause {
            milliseconds: pause_after(&frame),
        };
        self.flagged(frame)
            .chunks(self.chunk_length)
            .map(|chunk| Request::Write {
                characteristic: self.commands,
                value: chunk.to_vec(),
                with_response: self.with_response,
            })
            .chain(std::iter::once(pause))
            .collect()
    }

    fn flagged(&self, frame: Vec<u8>) -> Vec<u8> {
        if self.chunk_length == PRE_EXCHANGE_CHUNK_LENGTH {
            frame
        } else {
            mark_after_mtu_exchange(frame)
        }
    }
}

/// The vendor queue waits after each frame before writing the next one, longer for history queries.
fn pause_after(frame: &[u8]) -> u32 {
    match decode_frame(frame).map(|frame| frame.command) {
        Ok(SHORT_PAUSE_COMMAND) => SHORT_PAUSE_MS,
        Ok(LEGACY_HISTORY_COMMAND) => LEGACY_HISTORY_PAUSE_MS,
        Ok(command) if LONG_PAUSE_COMMANDS.contains(&command) => LONG_PAUSE_MS,
        _ => DEFAULT_PAUSE_MS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Uuid;

    const COMMANDS: Characteristic = Characteristic {
        service: Uuid::short(0xFEEA),
        uuid: Uuid::short(0xFEE2),
    };
    const PROTOCOL_VERSION_QUERY: [u8; 6] = [0xFE, 0xEA, 0x10, 0x06, 0x5A, 0x00];

    fn written_values(requests: &[Request]) -> Vec<Vec<u8>> {
        requests
            .iter()
            .filter_map(|request| match request {
                Request::Write { value, .. } => Some(value.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn writes_a_frame_with_response_then_pauses_200_ms() {
        assert_eq!(
            Link::new(COMMANDS).send(PROTOCOL_VERSION_QUERY.to_vec()),
            vec![
                Request::Write {
                    characteristic: COMMANDS,
                    value: PROTOCOL_VERSION_QUERY.to_vec(),
                    with_response: true,
                },
                Request::Pause { milliseconds: 200 },
            ]
        );
    }

    #[test]
    fn cuts_a_frame_into_20_byte_chunks_before_the_mtu_exchange() {
        let frame = [0xFE, 0xEA, 0x10, 0x19, 0x12]
            .into_iter()
            .chain([0; 20])
            .collect();

        assert_eq!(
            written_values(&Link::new(COMMANDS).send(frame))
                .iter()
                .map(Vec::len)
                .collect::<Vec<_>>(),
            vec![20, 5]
        );
    }

    #[test]
    fn writes_without_response_on_v1() {
        let requests = Link::new(COMMANDS)
            .without_response()
            .send(PROTOCOL_VERSION_QUERY.to_vec());

        assert!(matches!(
            requests[0],
            Request::Write {
                with_response: false,
                ..
            }
        ));
    }

    #[test]
    fn rounds_the_chunk_down_to_whole_words_of_the_mtu_payload() {
        let link = Link::new(COMMANDS).after_mtu_exchange(250);

        assert_eq!(link.chunk_length, 244);
    }

    #[test]
    fn keeps_20_byte_chunks_below_the_smallest_mtu() {
        let link = Link::new(COMMANDS).after_mtu_exchange(10);

        assert_eq!(link.chunk_length, 20);
    }

    #[test]
    fn flags_frames_0x20_once_chunks_grow_past_20_bytes() {
        let requests = Link::new(COMMANDS)
            .after_mtu_exchange(247)
            .send(PROTOCOL_VERSION_QUERY.to_vec());

        assert_eq!(
            written_values(&requests),
            vec![vec![0xFE, 0xEA, 0x20, 0x06, 0x5A, 0x00]]
        );
    }

    #[test]
    fn keeps_flag_0x10_when_the_mtu_leaves_20_byte_chunks() {
        let requests = Link::new(COMMANDS)
            .after_mtu_exchange(23)
            .send(PROTOCOL_VERSION_QUERY.to_vec());

        assert_eq!(
            written_values(&requests),
            vec![PROTOCOL_VERSION_QUERY.to_vec()]
        );
    }

    #[test]
    fn pauses_a_second_after_a_0x33_history_query() {
        assert_eq!(pause_after(&[0xFE, 0xEA, 0x10, 0x06, 0x33, 0x03]), 1_000);
    }

    #[test]
    fn pauses_half_a_second_after_a_0x36_heart_rate_query() {
        assert_eq!(pause_after(&[0xFE, 0xEA, 0x10, 0x06, 0x36, 0x00]), 500);
    }

    #[test]
    fn pauses_50_ms_after_0x67() {
        assert_eq!(pause_after(&[0xFE, 0xEA, 0x10, 0x05, 0x67]), 50);
    }
}
