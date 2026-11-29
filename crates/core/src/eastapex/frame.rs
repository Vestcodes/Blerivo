use super::Error;

const HEADER: u8 = 0xEA;
const TRAILER: u8 = 0xEF;
const LENGTH_OFFSET: usize = 1;
const COMMAND_OFFSET: usize = 3;
const PAYLOAD_OFFSET: usize = 5;
const COMMAND_LENGTH: usize = 2;
const MINIMUM_FRAME_LENGTH: usize = PAYLOAD_OFFSET + 1;
/// The header, the length field and the trailer, which the declared length leaves out.
const UNCOUNTED_LENGTH: usize = 4;
const PIECE_SIZE_BEFORE_MTU_REPORT: usize = 20;
const LARGEST_REQUESTED_MTU: u32 = 128;
const ATT_HEADER_LENGTH: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub command: u16,
    pub payload: Vec<u8>,
}

/// `[EA][length u16 LE][command u16 LE][protobuf][EF]`; the length counts the command and the protobuf.
pub fn encode_frame(command: u16, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let length =
        u16::try_from(COMMAND_LENGTH + payload.len()).map_err(|_| Error::PayloadTooLong {
            length: payload.len(),
        })?;
    let mut frame = vec![HEADER];
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(&command.to_le_bytes());
    frame.extend_from_slice(payload);
    frame.push(TRAILER);
    Ok(frame)
}

/// Frames carry no checksum: a frame is whole when its header, length and trailer agree.
pub fn decode_frame(bytes: &[u8]) -> Result<Frame, Error> {
    if bytes.first() != Some(&HEADER) {
        return Err(Error::MissingHeader);
    }
    if bytes.len() < MINIMUM_FRAME_LENGTH {
        return Err(Error::FrameTooShort {
            length: bytes.len(),
        });
    }
    let declared = frame_length(bytes[LENGTH_OFFSET], bytes[LENGTH_OFFSET + 1]);
    if declared != bytes.len() {
        return Err(Error::LengthMismatch {
            declared,
            actual: bytes.len(),
        });
    }
    if bytes.last() != Some(&TRAILER) {
        return Err(Error::MissingTrailer);
    }
    Ok(Frame {
        command: u16::from_le_bytes([bytes[COMMAND_OFFSET], bytes[COMMAND_OFFSET + 1]]),
        payload: bytes[PAYLOAD_OFFSET..bytes.len() - 1].to_vec(),
    })
}

fn frame_length(low: u8, high: u8) -> usize {
    usize::from(u16::from_le_bytes([low, high])) + UNCOUNTED_LENGTH
}

/// How many bytes of a frame go in one write; the pieces carry no header of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PieceSize(usize);

impl PieceSize {
    /// From connecting until the watch reports its MTU on 8802.
    pub const BEFORE_MTU_REPORT: PieceSize = PieceSize(PIECE_SIZE_BEFORE_MTU_REPORT);

    /// The reported MTU, capped at the 128 the vendor app requests, less the ATT header.
    pub fn after_mtu_report(mtu: u32) -> Result<PieceSize, Error> {
        mtu.min(LARGEST_REQUESTED_MTU)
            .checked_sub(ATT_HEADER_LENGTH)
            .filter(|size| *size > 0)
            .map(|size| PieceSize(size as usize))
            .ok_or(Error::MtuTooSmall { mtu })
    }

    /// Write each piece once the previous write completes.
    pub fn pieces<'a>(&self, frame: &'a [u8]) -> std::slice::Chunks<'a, u8> {
        frame.chunks(self.0)
    }
}

/// Joins the notifications of one characteristic into frames by their declared length.
#[derive(Debug, Default)]
pub struct FrameAssembler {
    pending: Vec<u8>,
}

impl FrameAssembler {
    /// Returns every frame the piece completes: history pieces can hold several frames glued together.
    pub fn push(&mut self, piece: &[u8]) -> Result<Vec<Frame>, Error> {
        if self.pending.is_empty() && piece.first() != Some(&HEADER) {
            return Err(Error::ContinuationWithoutStart);
        }
        self.pending.extend_from_slice(piece);
        let frames = self.take_complete_frames();
        if frames.is_err() {
            self.pending.clear();
        }
        frames
    }

    fn take_complete_frames(&mut self) -> Result<Vec<Frame>, Error> {
        let mut frames = Vec::new();
        while let Some(length) = self.next_frame_length()? {
            frames.push(decode_frame(&self.pending[..length])?);
            self.pending.drain(..length);
        }
        Ok(frames)
    }

    fn next_frame_length(&self) -> Result<Option<usize>, Error> {
        let Some(&first) = self.pending.first() else {
            return Ok(None);
        };
        if first != HEADER {
            return Err(Error::MissingHeader);
        }
        let [_, low, high, ..] = self.pending[..] else {
            return Ok(None);
        };
        let length = frame_length(low, high);
        Ok((self.pending.len() >= length).then_some(length))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HISTORY_ACK: [u8; 11] = [
        0xEA, 0x07, 0x00, 0xB8, 0x0B, 0x08, 0xB9, 0x17, 0x10, 0x02, 0xEF,
    ];

    fn history_ack() -> Frame {
        Frame {
            command: 3000,
            payload: vec![0x08, 0xB9, 0x17, 0x10, 0x02],
        }
    }

    #[test]
    fn builds_the_documented_watch_info_read() {
        assert_eq!(
            encode_frame(2, &[0x08, 0x03]),
            Ok(vec![0xEA, 0x04, 0x00, 0x02, 0x00, 0x08, 0x03, 0xEF])
        );
    }

    #[test]
    fn rejects_a_payload_whose_length_with_the_command_overflows_u16() {
        assert_eq!(
            encode_frame(2, &[0; 65_534]),
            Err(Error::PayloadTooLong { length: 65_534 })
        );
    }

    #[test]
    fn decodes_the_documented_history_ack() {
        assert_eq!(decode_frame(&HISTORY_ACK), Ok(history_ack()));
    }

    #[test]
    fn rejects_bytes_without_the_ea_header() {
        assert_eq!(decode_frame(&HISTORY_ACK[1..]), Err(Error::MissingHeader));
    }

    #[test]
    fn rejects_bytes_shorter_than_an_empty_frame() {
        assert_eq!(
            decode_frame(&[0xEA, 0x01, 0x00, 0x02, 0xEF]),
            Err(Error::FrameTooShort { length: 5 })
        );
    }

    #[test]
    fn rejects_a_frame_longer_than_declared() {
        let mut longer = HISTORY_ACK.to_vec();
        longer.push(0xEF);

        assert_eq!(
            decode_frame(&longer),
            Err(Error::LengthMismatch {
                declared: 11,
                actual: 12
            })
        );
    }

    #[test]
    fn rejects_a_frame_without_the_ef_trailer() {
        let mut unterminated = HISTORY_ACK;
        unterminated[10] = 0x00;

        assert_eq!(decode_frame(&unterminated), Err(Error::MissingTrailer));
    }

    #[test]
    fn cuts_a_frame_into_20_byte_pieces_before_the_mtu_report() {
        let lengths: Vec<usize> = PieceSize::BEFORE_MTU_REPORT
            .pieces(&[0; 45])
            .map(<[u8]>::len)
            .collect();

        assert_eq!(lengths, vec![20, 20, 5]);
    }

    #[test]
    fn caps_the_piece_size_at_125_bytes() {
        assert_eq!(PieceSize::after_mtu_report(247), Ok(PieceSize(125)));
    }

    #[test]
    fn takes_the_att_header_off_a_smaller_mtu() {
        assert_eq!(PieceSize::after_mtu_report(100), Ok(PieceSize(97)));
    }

    #[test]
    fn rejects_an_mtu_with_no_room_for_a_piece() {
        assert_eq!(
            PieceSize::after_mtu_report(3),
            Err(Error::MtuTooSmall { mtu: 3 })
        );
    }

    #[test]
    fn assembles_a_frame_split_before_its_length_field() {
        let mut assembler = FrameAssembler::default();
        let first = assembler.push(&HISTORY_ACK[..2]);
        let second = assembler.push(&HISTORY_ACK[2..]);

        assert_eq!((first, second), (Ok(vec![]), Ok(vec![history_ack()])));
    }

    #[test]
    fn reads_an_ea_byte_at_the_start_of_a_continuation_as_data() {
        let frame = encode_frame(3001, &[0xEA; 30]).unwrap();
        let mut assembler = FrameAssembler::default();
        let pieces: Vec<_> = PieceSize::BEFORE_MTU_REPORT
            .pieces(&frame)
            .map(|piece| assembler.push(piece))
            .collect();

        assert_eq!(
            pieces,
            vec![
                Ok(vec![]),
                Ok(vec![Frame {
                    command: 3001,
                    payload: vec![0xEA; 30]
                }])
            ]
        );
    }

    #[test]
    fn splits_frames_glued_into_one_notification() {
        let mut assembler = FrameAssembler::default();

        assert_eq!(
            assembler.push(&[HISTORY_ACK, HISTORY_ACK].concat()),
            Ok(vec![history_ack(), history_ack()])
        );
    }

    #[test]
    fn rejects_a_continuation_before_any_frame_start() {
        let mut assembler = FrameAssembler::default();

        assert_eq!(
            assembler.push(&HISTORY_ACK[1..]),
            Err(Error::ContinuationWithoutStart)
        );
    }

    #[test]
    fn rejects_bytes_glued_after_a_frame_that_start_no_other() {
        let mut assembler = FrameAssembler::default();

        assert_eq!(
            assembler.push(&[&HISTORY_ACK[..], &[0x00]].concat()),
            Err(Error::MissingHeader)
        );
    }

    #[test]
    fn starts_afresh_after_a_malformed_frame() {
        let mut assembler = FrameAssembler::default();
        let _ = assembler.push(&[0xEA, 0x00, 0x00, 0x00]);

        assert_eq!(assembler.push(&HISTORY_ACK), Ok(vec![history_ack()]));
    }
}
