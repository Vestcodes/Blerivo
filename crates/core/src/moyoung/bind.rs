use super::{Error, Frame, encode_frame};
use crate::session::SavedState;

const BIND_COMMAND: u8 = 0x77;
const BIND_SUBCOMMAND: u8 = 0x04;
const BIND_STATE_COMMAND: u8 = 0x87;
const BOUND_VIBRATION_COMMAND: u8 = 0x53;
const BOUND_VIBRATION: u8 = 0x0C;
const REMOVE_BOND_COMMAND: u8 = 0xF8;
const BIND_ID_LENGTH: usize = 6;
const BIND_ID_BITS: u64 = 48;
const BIND_STATE_LENGTH: usize = 2;
const REFUSED: u8 = 0;
const BOUND: u8 = 1;
const SAVED_STATE_VERSION: u8 = 1;

/// The low 48 bits of the bind time in milliseconds, which the app keeps and sends on every bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindId([u8; BIND_ID_LENGTH]);

impl BindId {
    pub fn from_bind_time(milliseconds: u64) -> Self {
        let low_bits = milliseconds & ((1 << BIND_ID_BITS) - 1);
        let bytes = low_bits.to_be_bytes();
        let mut id = [0; BIND_ID_LENGTH];
        id.copy_from_slice(&bytes[bytes.len() - BIND_ID_LENGTH..]);
        BindId(id)
    }

    pub fn to_saved_state(self) -> SavedState {
        let mut bytes = vec![SAVED_STATE_VERSION];
        bytes.extend_from_slice(&self.0);
        SavedState(bytes)
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        match state.0.split_first() {
            Some((&SAVED_STATE_VERSION, id)) => id
                .try_into()
                .map(BindId)
                .map_err(|_| Error::InvalidSavedState),
            _ => Err(Error::InvalidSavedState),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindState {
    Refused,
    Bound,
    Unknown(u8),
}

/// Sent only when the advertised function bits include 0x0800; the watch answers on 0x87.
pub fn bind_command(id: BindId) -> Vec<u8> {
    let mut payload = vec![BIND_SUBCOMMAND];
    payload.extend_from_slice(&id.0);
    encode_frame(BIND_COMMAND, &payload).expect("a bind payload always fits a frame")
}

/// 0x87 also carries drink-water, max-heart-rate and hand-wash settings; only sub-code 4 is the bind state.
pub fn is_bind_state(frame: &Frame) -> bool {
    frame.command == BIND_STATE_COMMAND && frame.payload.first() == Some(&BIND_SUBCOMMAND)
}

/// Decodes a 0x87 04 reply; on a refusal the vendor app forgets the watch.
pub fn decode_bind_state(payload: &[u8]) -> Result<BindState, Error> {
    let [subcommand, state, ..] = *payload else {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum: BIND_STATE_LENGTH,
        });
    };
    if subcommand != BIND_SUBCOMMAND {
        return Err(Error::UnexpectedSubcommand { subcommand });
    }
    Ok(match state {
        REFUSED => BindState::Refused,
        BOUND => BindState::Bound,
        other => BindState::Unknown(other),
    })
}

/// Sent once on the first connection after a bind; the watch vibrates.
pub fn bound_vibration_command() -> Vec<u8> {
    encode_frame(BOUND_VIBRATION_COMMAND, &[BOUND_VIBRATION])
        .expect("a one-byte payload always fits a frame")
}

/// The vendor SDK reports the unbind done once this frame is written.
pub fn remove_bond_command() -> Vec<u8> {
    encode_frame(REMOVE_BOND_COMMAND, &[]).expect("an empty payload always fits a frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_the_bind_id_it_saved() {
        let id = BindId::from_bind_time(1_795_926_600_000);

        assert_eq!(BindId::from_saved_state(&id.to_saved_state()), Ok(id));
    }

    #[test]
    fn rejects_saved_state_of_another_version() {
        let state = SavedState(vec![0x02, 0x01, 0xA2, 0x25, 0x91, 0x29, 0x40]);

        assert_eq!(
            BindId::from_saved_state(&state),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn sends_the_bind_id_big_endian_after_subcommand_4() {
        let id = BindId::from_bind_time(1_795_946_400_123);

        assert_eq!(
            bind_command(id),
            vec![
                0xFE, 0xEA, 0x10, 0x0C, 0x77, 0x04, 0x01, 0xA2, 0x26, 0xBF, 0x49, 0x7B
            ]
        );
    }

    #[test]
    fn keeps_only_the_low_48_bits_of_the_bind_time() {
        let id = BindId::from_bind_time(0x0123_4567_89AB_CDEF);

        assert_eq!(id, BindId([0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF]));
    }

    #[test]
    fn recognises_a_0x87_04_frame_as_the_bind_state() {
        let frame = Frame {
            command: 0x87,
            payload: vec![0x04, 0x01],
        };

        assert!(is_bind_state(&frame));
    }

    #[test]
    fn does_not_take_a_0x87_setting_for_the_bind_state() {
        let drink_water_setting = Frame {
            command: 0x87,
            payload: vec![0x01, 0x01],
        };

        assert!(!is_bind_state(&drink_water_setting));
    }

    #[test]
    fn does_not_take_the_0x77_pending_reply_for_the_bind_state() {
        let pending = Frame {
            command: 0x77,
            payload: vec![0x04, 0xFF],
        };

        assert!(!is_bind_state(&pending));
    }

    #[test]
    fn reads_state_1_as_bound() {
        assert_eq!(decode_bind_state(&[0x04, 0x01]), Ok(BindState::Bound));
    }

    #[test]
    fn reads_state_0_as_refused() {
        assert_eq!(decode_bind_state(&[0x04, 0x00]), Ok(BindState::Refused));
    }

    #[test]
    fn keeps_an_undocumented_state() {
        assert_eq!(decode_bind_state(&[0x04, 0x07]), Ok(BindState::Unknown(7)));
    }

    #[test]
    fn rejects_a_0x87_reply_that_is_not_a_bind_state() {
        assert_eq!(
            decode_bind_state(&[0x02, 0x01]),
            Err(Error::UnexpectedSubcommand { subcommand: 2 })
        );
    }

    #[test]
    fn rejects_a_bind_state_without_its_state_byte() {
        assert_eq!(
            decode_bind_state(&[0x04]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn builds_the_documented_bound_vibration() {
        assert_eq!(
            bound_vibration_command(),
            vec![0xFE, 0xEA, 0x10, 0x06, 0x53, 0x0C]
        );
    }

    #[test]
    fn builds_the_documented_remove_bond() {
        assert_eq!(remove_bond_command(), vec![0xFE, 0xEA, 0x10, 0x05, 0xF8]);
    }
}
