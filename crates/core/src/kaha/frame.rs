use super::Error;

const HEADER_LENGTH: usize = 4;
const MULTIPACKET_MARKER: u8 = 0x7F;
const FIRST_PACKET_HEADER_LENGTH: usize = 12;
const REPLY_BIT: u8 = 0x80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub class: u8,
    pub command: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    /// A reply carries the request's class with bit 7 set and the request's command.
    pub fn answers(&self, request: &[u8]) -> bool {
        matches!(request, [class, command, ..] if self.class == class | REPLY_BIT && self.command == *command)
    }
}

/// `[class][command][total length u16 LE][payload]`; the length counts the 4 header bytes.
pub fn encode_frame(class: u8, command: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let total_length = HEADER_LENGTH + payload.len();
    let length = u16::try_from(total_length).map_err(|_| Error::PayloadTooLong {
        length: payload.len(),
    })?;
    let mut frame = Vec::with_capacity(total_length);
    frame.extend_from_slice(&[class, command]);
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

pub fn decode_frame(bytes: &[u8]) -> Result<Frame, Error> {
    let [class, command, low, high, payload @ ..] = bytes else {
        return Err(Error::FrameTooShort {
            length: bytes.len(),
        });
    };
    let declared = usize::from(u16::from_le_bytes([*low, *high]));
    if declared != bytes.len() {
        return Err(Error::LengthMismatch {
            declared,
            actual: bytes.len(),
        });
    }
    Ok(Frame {
        class: *class,
        command: *command,
        payload: payload.to_vec(),
    })
}

#[derive(Debug)]
struct PendingMultipacket {
    class: u8,
    command: u8,
    packet_count: u16,
    declared_length: usize,
    next_sequence: u16,
    payload: Vec<u8>,
}

/// Turns notifications into frames: single frames pass through, `7f` multipacket frames are joined in order.
#[derive(Debug, Default)]
pub struct FrameReceiver {
    pending: Option<PendingMultipacket>,
}

impl FrameReceiver {
    pub fn push(&mut self, packet: &[u8]) -> Result<Option<Frame>, Error> {
        if packet.first() != Some(&MULTIPACKET_MARKER) {
            return decode_frame(packet).map(Some);
        }
        let sequence = packet_sequence(packet)?;
        if sequence == 0 {
            self.start(packet)?;
        } else {
            self.continue_with(sequence, &packet[HEADER_LENGTH..])?;
        }
        self.finish_if_complete()
    }

    /// The first packet carries the frame count, class, command and total length.
    fn start(&mut self, packet: &[u8]) -> Result<(), Error> {
        if packet.len() < FIRST_PACKET_HEADER_LENGTH {
            return Err(Error::FrameTooShort {
                length: packet.len(),
            });
        }
        self.pending = Some(PendingMultipacket {
            class: packet[8],
            command: packet[9],
            packet_count: u16::from_le_bytes([packet[4], packet[5]]),
            declared_length: usize::from(u16::from_le_bytes([packet[10], packet[11]])),
            next_sequence: 1,
            payload: packet[FIRST_PACKET_HEADER_LENGTH..].to_vec(),
        });
        Ok(())
    }

    fn continue_with(&mut self, sequence: u16, payload: &[u8]) -> Result<(), Error> {
        let pending = self
            .pending
            .as_mut()
            .ok_or(Error::ContinuationWithoutStart)?;
        if sequence != pending.next_sequence {
            let expected = pending.next_sequence;
            self.pending = None;
            return Err(Error::SequenceGap {
                expected,
                actual: sequence,
            });
        }
        pending.next_sequence += 1;
        pending.payload.extend_from_slice(payload);
        Ok(())
    }

    fn finish_if_complete(&mut self) -> Result<Option<Frame>, Error> {
        match self.pending.take() {
            Some(pending) if pending.next_sequence >= pending.packet_count => {
                pending.into_frame().map(Some)
            }
            still_pending => {
                self.pending = still_pending;
                Ok(None)
            }
        }
    }
}

impl PendingMultipacket {
    fn into_frame(self) -> Result<Frame, Error> {
        let actual = self.payload.len() + FIRST_PACKET_HEADER_LENGTH;
        if actual != self.declared_length {
            return Err(Error::LengthMismatch {
                declared: self.declared_length,
                actual,
            });
        }
        Ok(Frame {
            class: self.class,
            command: self.command,
            payload: self.payload,
        })
    }
}

fn packet_sequence(packet: &[u8]) -> Result<u16, Error> {
    match packet {
        [_, _, low, high, ..] => Ok(u16::from_le_bytes([*low, *high])),
        _ => Err(Error::FrameTooShort {
            length: packet.len(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_class_command_and_little_endian_total_length() {
        assert_eq!(
            encode_frame(0x01, 0x00, &[0x00]),
            Ok(vec![0x01, 0x00, 0x05, 0x00, 0x00])
        );
    }

    #[test]
    fn rejects_a_payload_that_overflows_the_length_field() {
        assert_eq!(
            encode_frame(0x01, 0x00, &vec![0; 65_532]),
            Err(Error::PayloadTooLong { length: 65_532 })
        );
    }

    #[test]
    fn decodes_the_class_command_and_payload_of_a_single_frame() {
        assert_eq!(
            decode_frame(&[0x81, 0x00, 0x07, 0x00, 0xAA, 0xBB, 0xCC]),
            Ok(Frame {
                class: 0x81,
                command: 0x00,
                payload: vec![0xAA, 0xBB, 0xCC]
            })
        );
    }

    #[test]
    fn rejects_bytes_shorter_than_the_header() {
        assert_eq!(
            decode_frame(&[0x81, 0x00, 0x04]),
            Err(Error::FrameTooShort { length: 3 })
        );
    }

    #[test]
    fn rejects_a_frame_whose_length_field_disagrees() {
        assert_eq!(
            decode_frame(&[0x81, 0x00, 0x08, 0x00, 0xAA]),
            Err(Error::LengthMismatch {
                declared: 8,
                actual: 5
            })
        );
    }

    #[test]
    fn answers_a_request_with_its_class_plus_bit_7_and_its_command() {
        let reply = Frame {
            class: 0x81,
            command: 0x06,
            payload: vec![],
        };

        assert!(reply.answers(&[0x01, 0x06, 0x07, 0x00]));
    }

    #[test]
    fn does_not_take_a_watch_initiated_frame_for_a_reply() {
        let live_steps = Frame {
            class: 0x06,
            command: 0x81,
            payload: vec![],
        };

        assert!(!live_steps.answers(&[0x06, 0x81]));
    }

    #[test]
    fn passes_a_single_frame_straight_through() {
        let mut receiver = FrameReceiver::default();

        assert_eq!(
            receiver.push(&[0x80, 0x06, 0x04, 0x00]),
            Ok(Some(Frame {
                class: 0x80,
                command: 0x06,
                payload: vec![]
            }))
        );
    }

    #[test]
    fn joins_multipacket_payloads_once_every_packet_arrived() {
        let mut receiver = FrameReceiver::default();
        let first = receiver.push(&[
            0x7F, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x81, 0x06, 0x10, 0x00, 0xAA, 0xBB,
        ]);
        let second = receiver.push(&[0x7F, 0x00, 0x01, 0x00, 0xCC, 0xDD]);

        assert_eq!(
            (first, second),
            (
                Ok(None),
                Ok(Some(Frame {
                    class: 0x81,
                    command: 0x06,
                    payload: vec![0xAA, 0xBB, 0xCC, 0xDD]
                }))
            )
        );
    }

    #[test]
    fn rejects_a_continuation_before_the_first_packet() {
        let mut receiver = FrameReceiver::default();

        assert_eq!(
            receiver.push(&[0x7F, 0x00, 0x01, 0x00, 0xCC]),
            Err(Error::ContinuationWithoutStart)
        );
    }

    #[test]
    fn rejects_a_packet_that_skips_a_sequence_number() {
        let mut receiver = FrameReceiver::default();
        let _ = receiver.push(&[
            0x7F, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x81, 0x06, 0x12, 0x00, 0xAA, 0xBB,
        ]);

        assert_eq!(
            receiver.push(&[0x7F, 0x00, 0x02, 0x00, 0xCC]),
            Err(Error::SequenceGap {
                expected: 1,
                actual: 2
            })
        );
    }

    #[test]
    fn rejects_a_joined_payload_that_disagrees_with_the_declared_length() {
        let mut receiver = FrameReceiver::default();

        assert_eq!(
            receiver.push(&[
                0x7F, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x81, 0x06, 0x20, 0x00, 0xAA, 0xBB,
            ]),
            Err(Error::LengthMismatch {
                declared: 32,
                actual: 14
            })
        );
    }

    #[test]
    fn rejects_a_first_packet_shorter_than_its_header() {
        let mut receiver = FrameReceiver::default();

        assert_eq!(
            receiver.push(&[0x7F, 0x00, 0x00, 0x00, 0x01]),
            Err(Error::FrameTooShort { length: 5 })
        );
    }
}
