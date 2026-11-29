use super::Error;

const START: u8 = 0xC1;
const MIDDLE: u8 = 0xC2;
const END: u8 = 0xC3;
const DEFAULT_FLAGS: u8 = 0x01;
const DEFAULT_HEAD_MODEL: u8 = 0x01;
const REQUEST_CODE: u8 = 0x00;
pub(super) const HEADER_LENGTH: usize = 11;
const KEY_INDEX: usize = 4;
const CMD_INDEX: usize = 5;
const LENGTH_INDEX: usize = 6;
const CODE_INDEX: usize = 10;
const EMPTY_BODY_CRC: [u8; 2] = [0x00, 0x00];
const SEQUENCE_LIMIT: u8 = 0x80;
const LARGE_MTU: u32 = 450;
const LARGEST_PACKET: usize = 440;
const MEDIUM_MTU: u32 = 180;
const MEDIUM_MTU_MARGIN: usize = 10;
const SMALL_MTU_MARGIN: usize = 2;

/// A command, as the `cmd` and `key` (sub id) header bytes name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandId {
    pub cmd: u8,
    pub key: u8,
}

/// The message counter, 0 to 127; continuation packets repeat their message's value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sequence(u8);

impl Sequence {
    pub fn next(self) -> Sequence {
        Sequence((self.0 + 1) % SEQUENCE_LIMIT)
    }
}

/// A joined message; `code` is the header's result code, whose values the app leaves unnamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub command: CommandId,
    pub code: u8,
    pub payload: Vec<u8>,
}

/// `C1 [sequence] [flags] [head model] [key] [cmd] [11 + length u32 LE] [code]` then the protobuf body.
pub fn encode_request(
    sequence: Sequence,
    command: CommandId,
    body: &[u8],
) -> Result<Vec<u8>, Error> {
    let total_length = u32::try_from(HEADER_LENGTH + body.len())
        .map_err(|_| Error::MessageTooLong { length: body.len() })?;
    let mut frame = vec![
        START,
        sequence.0,
        DEFAULT_FLAGS,
        DEFAULT_HEAD_MODEL,
        command.key,
        command.cmd,
    ];
    frame.extend_from_slice(&total_length.to_le_bytes());
    frame.push(REQUEST_CODE);
    frame.extend_from_slice(body);
    Ok(frame)
}

/// A command without a body ends in the CRC of an empty list, 00 00, which the length leaves out.
pub fn encode_bodiless_request(sequence: Sequence, command: CommandId) -> Vec<u8> {
    let mut frame =
        encode_request(sequence, command, &[]).expect("an empty body always fits a frame");
    frame.extend_from_slice(&EMPTY_BODY_CRC);
    frame
}

/// The packet size the transfer-size reply allows.
pub fn packet_size(transfer_size: u32) -> usize {
    let size = transfer_size as usize;
    if transfer_size > LARGE_MTU {
        LARGEST_PACKET
    } else if transfer_size > MEDIUM_MTU {
        size - MEDIUM_MTU_MARGIN
    } else {
        size.saturating_sub(SMALL_MTU_MARGIN)
    }
}

/// The first packet holds `packet_size` bytes; each later one is C2 (C3 for the last) and the sequence, then up to `packet_size` bytes.
pub fn split_packets(frame: &[u8], packet_size: usize) -> Vec<Vec<u8>> {
    let (first, rest) = frame.split_at(packet_size.min(frame.len()));
    let sequence = frame[1];
    let chunks: Vec<&[u8]> = rest.chunks(packet_size).collect();
    let last = chunks.len().saturating_sub(1);
    let continuations = chunks.iter().enumerate().map(|(position, chunk)| {
        let frame_type = if position == last { END } else { MIDDLE };
        let mut packet = vec![frame_type, sequence];
        packet.extend_from_slice(chunk);
        packet
    });
    std::iter::once(first.to_vec())
        .chain(continuations)
        .collect()
}

/// Joins packets by sequence until the declared length has arrived; bytes past it are the unchecked trailer.
#[derive(Debug, Default)]
pub struct MessageAssembler {
    pending: Option<Vec<u8>>,
}

impl MessageAssembler {
    pub fn push(&mut self, packet: &[u8]) -> Result<Option<Message>, Error> {
        let joined = match packet.first() {
            Some(&START) => self.start(packet)?,
            Some(&MIDDLE | &END) => self.continue_with(packet)?,
            Some(&frame_type) => return Err(Error::UnsupportedFrameType { frame_type }),
            None => return Err(Error::PacketTooShort { length: 0 }),
        };
        let total_length = total_length(&joined)?;
        if joined.len() < total_length {
            self.pending = Some(joined);
            return Ok(None);
        }
        Ok(Some(Message {
            command: CommandId {
                cmd: joined[CMD_INDEX],
                key: joined[KEY_INDEX],
            },
            code: joined[CODE_INDEX],
            payload: joined[HEADER_LENGTH..total_length].to_vec(),
        }))
    }

    fn start(&mut self, packet: &[u8]) -> Result<Vec<u8>, Error> {
        self.pending = None;
        if packet.len() < HEADER_LENGTH {
            return Err(Error::PacketTooShort {
                length: packet.len(),
            });
        }
        Ok(packet.to_vec())
    }

    fn continue_with(&mut self, packet: &[u8]) -> Result<Vec<u8>, Error> {
        let mut joined = self.pending.take().ok_or(Error::ContinuationWithoutStart)?;
        let [_, sequence, data @ ..] = packet else {
            return Err(Error::PacketTooShort {
                length: packet.len(),
            });
        };
        if *sequence != joined[1] {
            return Err(Error::SequenceMismatch {
                expected: joined[1],
                actual: *sequence,
            });
        }
        joined.extend_from_slice(data);
        Ok(joined)
    }
}

fn total_length(header: &[u8]) -> Result<usize, Error> {
    let bytes = [
        header[LENGTH_INDEX],
        header[LENGTH_INDEX + 1],
        header[LENGTH_INDEX + 2],
        header[LENGTH_INDEX + 3],
    ];
    let total_length = u32::from_le_bytes(bytes) as usize;
    if total_length < HEADER_LENGTH {
        return Err(Error::LengthBelowHeader { total_length });
    }
    Ok(total_length)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: CommandId = CommandId { cmd: 1, key: 0 };
    const HEALTH_REALTIME: CommandId = CommandId { cmd: 0x44, key: 2 };

    #[test]
    fn encodes_the_documented_bodiless_device_info_request() {
        assert_eq!(
            encode_bodiless_request(Sequence(5), DEVICE),
            vec![
                0xC1, 0x05, 0x01, 0x01, 0x00, 0x01, 0x0B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
            ]
        );
    }

    #[test]
    fn counts_the_body_in_the_total_length_and_puts_the_key_before_the_cmd() {
        assert_eq!(
            encode_request(Sequence(0), HEALTH_REALTIME, &[0x08, 0x01]),
            Ok(vec![
                0xC1, 0x00, 0x01, 0x01, 0x02, 0x44, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x08, 0x01
            ])
        );
    }

    #[test]
    fn wraps_the_sequence_after_127() {
        assert_eq!(Sequence(0x7F).next(), Sequence(0));
    }

    #[test]
    fn counts_the_sequence_up() {
        assert_eq!(Sequence(5).next(), Sequence(6));
    }

    #[test]
    fn sizes_packets_from_the_transfer_size() {
        let sizes: Vec<_> = [451, 450, 181, 180, 23, 1]
            .into_iter()
            .map(packet_size)
            .collect();

        assert_eq!(sizes, vec![440, 440, 171, 178, 21, 0]);
    }

    #[test]
    fn splits_a_long_message_into_start_middle_and_end_packets() {
        let frame: Vec<u8> = vec![0xC1, 0x09, 1, 2, 3, 4, 5, 6, 7, 8];

        assert_eq!(
            split_packets(&frame, 4),
            vec![
                vec![0xC1, 0x09, 1, 2],
                vec![0xC2, 0x09, 3, 4, 5, 6],
                vec![0xC3, 0x09, 7, 8],
            ]
        );
    }

    #[test]
    fn keeps_a_short_message_in_one_packet() {
        let frame = encode_bodiless_request(Sequence(1), DEVICE);

        assert_eq!(split_packets(&frame, 20), vec![frame]);
    }

    #[test]
    fn drops_the_trailer_after_the_declared_length() {
        let mut assembler = MessageAssembler::default();
        let packet = [
            0xC1, 0x03, 0x01, 0x01, 0x00, 0x01, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x08, 0x2A, 0xAB,
            0xCD,
        ];

        assert_eq!(
            assembler.push(&packet),
            Ok(Some(Message {
                command: DEVICE,
                code: 0,
                payload: vec![0x08, 0x2A]
            }))
        );
    }

    #[test]
    fn joins_continuation_packets_of_the_same_message() {
        let mut assembler = MessageAssembler::default();
        let start = assembler.push(&[
            0xC1, 0x03, 0x01, 0x01, 0x00, 0x01, 0x0E, 0x00, 0x00, 0x00, 0x00, 0x08,
        ]);
        let end = assembler.push(&[0xC3, 0x03, 0x2A, 0x10]);

        assert_eq!(
            (start, end),
            (
                Ok(None),
                Ok(Some(Message {
                    command: DEVICE,
                    code: 0,
                    payload: vec![0x08, 0x2A, 0x10]
                }))
            )
        );
    }

    #[test]
    fn rejects_a_continuation_of_another_message() {
        let mut assembler = MessageAssembler::default();
        let _ = assembler.push(&[
            0xC1, 0x03, 0x01, 0x01, 0x00, 0x01, 0x0E, 0x00, 0x00, 0x00, 0x00,
        ]);

        assert_eq!(
            assembler.push(&[0xC3, 0x04, 0x2A]),
            Err(Error::SequenceMismatch {
                expected: 3,
                actual: 4
            })
        );
    }

    #[test]
    fn rejects_a_continuation_before_any_start() {
        assert_eq!(
            MessageAssembler::default().push(&[0xC2, 0x03, 0x2A]),
            Err(Error::ContinuationWithoutStart)
        );
    }

    #[test]
    fn rejects_a_continuation_without_its_sequence() {
        let mut assembler = MessageAssembler::default();
        let _ = assembler.push(&[
            0xC1, 0x03, 0x01, 0x01, 0x00, 0x01, 0x0E, 0x00, 0x00, 0x00, 0x00,
        ]);

        assert_eq!(
            assembler.push(&[0xC3]),
            Err(Error::PacketTooShort { length: 1 })
        );
    }

    #[test]
    fn rejects_a_start_packet_shorter_than_the_header() {
        assert_eq!(
            MessageAssembler::default().push(&[0xC1, 0x03, 0x01]),
            Err(Error::PacketTooShort { length: 3 })
        );
    }

    #[test]
    fn rejects_a_file_transfer_packet() {
        assert_eq!(
            MessageAssembler::default().push(&[0xD1, 0x00]),
            Err(Error::UnsupportedFrameType { frame_type: 0xD1 })
        );
    }

    #[test]
    fn rejects_an_empty_packet() {
        assert_eq!(
            MessageAssembler::default().push(&[]),
            Err(Error::PacketTooShort { length: 0 })
        );
    }

    #[test]
    fn rejects_a_total_length_shorter_than_the_header() {
        assert_eq!(
            MessageAssembler::default().push(&[
                0xC1, 0x03, 0x01, 0x01, 0x00, 0x01, 0x0A, 0x00, 0x00, 0x00, 0x00
            ]),
            Err(Error::LengthBelowHeader { total_length: 10 })
        );
    }
}
