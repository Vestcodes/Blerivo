use super::Error;

pub const PAYLOAD_LENGTH: usize = 14;
const FRAME_LENGTH: usize = 16;
const CHECKSUM_INDEX: usize = 15;
const ERROR_FLAG: u8 = 0x80;

/// The 14 bytes between the command byte and the checksum; reply fields count their offsets from here.
pub type Payload = [u8; PAYLOAD_LENGTH];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandFrame {
    pub command: u8,
    pub is_error: bool,
    pub payload: Payload,
}

impl CommandFrame {
    /// Replies are matched to the pending request by command byte.
    pub fn answers(&self, request: &[u8]) -> bool {
        request.first() == Some(&self.command)
    }
}

/// `[command][payload, zero-padded to 14 bytes][8-bit sum of bytes 0 to 14]`.
pub fn encode_command_frame(command: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    if payload.len() > PAYLOAD_LENGTH {
        return Err(Error::PayloadTooLong {
            length: payload.len(),
        });
    }
    let mut frame = vec![0; FRAME_LENGTH];
    frame[0] = command;
    frame[1..=payload.len()].copy_from_slice(payload);
    frame[CHECKSUM_INDEX] = checksum(&frame[..CHECKSUM_INDEX]);
    Ok(frame)
}

/// Bit 7 of a reply's command byte flags an error, which the vendor SDK masks off unread.
pub fn decode_command_frame(bytes: &[u8]) -> Result<CommandFrame, Error> {
    let frame: [u8; FRAME_LENGTH] = bytes.try_into().map_err(|_| Error::InvalidFrameLength {
        length: bytes.len(),
    })?;
    let [command, payload @ .., declared] = frame;
    let computed = checksum(&frame[..CHECKSUM_INDEX]);
    if declared != computed {
        return Err(Error::ChecksumMismatch { declared, computed });
    }
    Ok(CommandFrame {
        command: command & !ERROR_FLAG,
        is_error: command & ERROR_FLAG != 0,
        payload,
    })
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, &byte| sum.wrapping_add(byte))
}

#[cfg(test)]
pub(super) fn padded_payload(bytes: &[u8]) -> Payload {
    let mut payload = [0; PAYLOAD_LENGTH];
    payload[..bytes.len()].copy_from_slice(bytes);
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS_TODAY: [u8; 16] = [
        0x43, 0x00, 0x0F, 0x00, 0x5F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xB1,
    ];

    #[test]
    fn builds_the_documented_steps_request_with_padding_and_sum() {
        assert_eq!(
            encode_command_frame(0x43, &[0x00, 0x0F, 0x00, 0x5F]),
            Ok(STEPS_TODAY.to_vec())
        );
    }

    #[test]
    fn keeps_only_the_low_byte_of_the_sum() {
        assert_eq!(
            encode_command_frame(0xFF, &[0x02]).map(|frame| frame[CHECKSUM_INDEX]),
            Ok(0x01)
        );
    }

    #[test]
    fn fills_all_fourteen_payload_bytes() {
        assert_eq!(
            encode_command_frame(0x01, &[0x01; PAYLOAD_LENGTH]).map(|frame| frame[CHECKSUM_INDEX]),
            Ok(0x0F)
        );
    }

    #[test]
    fn rejects_a_payload_longer_than_fourteen_bytes() {
        assert_eq!(
            encode_command_frame(0x01, &[0; 15]),
            Err(Error::PayloadTooLong { length: 15 })
        );
    }

    #[test]
    fn decodes_the_command_and_payload_of_a_reply() {
        assert_eq!(
            decode_command_frame(&STEPS_TODAY),
            Ok(CommandFrame {
                command: 0x43,
                is_error: false,
                payload: padded_payload(&[0x00, 0x0F, 0x00, 0x5F])
            })
        );
    }

    #[test]
    fn reports_the_error_flag_and_masks_it_off_the_command() {
        let mut reply = STEPS_TODAY;
        reply[0] = 0xC3;
        reply[CHECKSUM_INDEX] = 0x31;

        assert_eq!(
            decode_command_frame(&reply).map(|frame| (frame.command, frame.is_error)),
            Ok((0x43, true))
        );
    }

    #[test]
    fn answers_a_request_with_the_same_command_byte() {
        let reply = decode_command_frame(&STEPS_TODAY).unwrap();

        assert!(reply.answers(&[0x43, 0x01]));
    }

    #[test]
    fn does_not_answer_a_request_with_another_command_byte() {
        let reply = decode_command_frame(&STEPS_TODAY).unwrap();

        assert!(!reply.answers(&[0x15]));
    }

    #[test]
    fn rejects_a_frame_that_is_not_sixteen_bytes() {
        assert_eq!(
            decode_command_frame(&STEPS_TODAY[..15]),
            Err(Error::InvalidFrameLength { length: 15 })
        );
    }

    #[test]
    fn rejects_a_frame_whose_sum_disagrees() {
        let mut corrupted = STEPS_TODAY;
        corrupted[1] = 0x01;

        assert_eq!(
            decode_command_frame(&corrupted),
            Err(Error::ChecksumMismatch {
                declared: 0xB1,
                computed: 0xB2
            })
        );
    }
}
