use super::Error;

const PAYLOAD_LENGTH: usize = 14;
const COMMAND_LENGTH: usize = 1;
const CHECKSUM_INDEX: usize = COMMAND_LENGTH + PAYLOAD_LENGTH;

/// `[command][payload zero-padded to 14 bytes][sum8 of the 15 bytes before it]`.
pub fn encode_command(command: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    if payload.len() > PAYLOAD_LENGTH {
        return Err(Error::PayloadTooLong {
            length: payload.len(),
        });
    }
    let mut frame = Vec::with_capacity(CHECKSUM_INDEX + 1);
    frame.push(command);
    frame.extend_from_slice(payload);
    frame.resize(CHECKSUM_INDEX, 0);
    frame.push(sum8(&frame));
    Ok(frame)
}

/// Low byte of the sum of `bytes`.
fn sum8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, &byte| sum.wrapping_add(byte))
}

/// The first `N` bytes after the command byte of a reply to `command`; replies carry no checksum to check.
pub fn reply_values<const N: usize>(notification: &[u8], command: u8) -> Result<[u8; N], Error> {
    let Some((&actual, payload)) = notification.split_first() else {
        return Err(too_short::<N>(notification));
    };
    if actual != command {
        return Err(Error::UnexpectedCommand {
            expected: command,
            actual,
        });
    }
    payload
        .first_chunk::<N>()
        .copied()
        .ok_or_else(|| too_short::<N>(notification))
}

fn too_short<const N: usize>(notification: &[u8]) -> Error {
    Error::ReplyTooShort {
        length: notification.len(),
        minimum: COMMAND_LENGTH + N,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BATTERY: u8 = 0x13;

    #[test]
    fn zero_pads_the_payload_and_appends_the_sum8() {
        assert_eq!(
            encode_command(0x09, &[0x01, 0x01]),
            Ok(vec![
                0x09, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x0B
            ])
        );
    }

    #[test]
    fn keeps_only_the_low_byte_of_the_sum() {
        assert_eq!(
            encode_command(0xFF, &[0x02]).map(|frame| frame[CHECKSUM_INDEX]),
            Ok(0x01)
        );
    }

    #[test]
    fn fills_a_frame_with_a_14_byte_payload() {
        assert_eq!(
            encode_command(0x01, &[0x01; 14]).map(|frame| frame.len()),
            Ok(16)
        );
    }

    #[test]
    fn rejects_a_payload_longer_than_14_bytes() {
        assert_eq!(
            encode_command(0x01, &[0x00; 15]),
            Err(Error::PayloadTooLong { length: 15 })
        );
    }

    #[test]
    fn returns_the_values_after_the_command_byte() {
        assert_eq!(
            reply_values::<1>(&[BATTERY, 0x5A, 0x00], BATTERY),
            Ok([0x5A])
        );
    }

    #[test]
    fn rejects_a_reply_to_another_command() {
        assert_eq!(
            reply_values::<1>(&[0x27, 0x5A], BATTERY),
            Err(Error::UnexpectedCommand {
                expected: BATTERY,
                actual: 0x27
            })
        );
    }

    #[test]
    fn rejects_a_reply_without_all_its_values() {
        assert_eq!(
            reply_values::<1>(&[BATTERY], BATTERY),
            Err(Error::ReplyTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn rejects_an_empty_notification() {
        assert_eq!(
            reply_values::<1>(&[], BATTERY),
            Err(Error::ReplyTooShort {
                length: 0,
                minimum: 2
            })
        );
    }
}
