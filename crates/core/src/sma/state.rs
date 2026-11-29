use super::Error;
use super::commands::{BoundWatch, DeviceId, SleepAlgorithm};
use super::records::{ActivityRecord, DeviceTime};
use crate::session::SavedState;

const VERSION: u8 = 2;
const NO_ACTIVITY: u8 = 0;
const HAS_ACTIVITY: u8 = 1;

/// What the app keeps between SMA syncs: the login the bind returned and where the day's step total stood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncState {
    pub watch: BoundWatch,
    pub last_activity: Option<ActivityRecord>,
}

impl SyncState {
    /// Version, device id (u32 LE), key count (u16 LE), keys (u16 LE), sleep algorithm, then 0 or 1 and the
    /// activity record.
    pub fn to_saved_state(&self) -> SavedState {
        let mut bytes = vec![VERSION];
        bytes.extend_from_slice(&self.watch.device_id.0.to_le_bytes());
        let key_count = u16::try_from(self.watch.data_keys.len()).unwrap_or(u16::MAX);
        bytes.extend_from_slice(&key_count.to_le_bytes());
        for key in self.watch.data_keys.iter().take(usize::from(key_count)) {
            bytes.extend_from_slice(&key.to_le_bytes());
        }
        bytes.push(self.watch.sleep_algorithm.0);
        match self.last_activity {
            Some(record) => {
                bytes.push(HAS_ACTIVITY);
                bytes.extend_from_slice(&record.at.0.to_le_bytes());
                bytes.extend_from_slice(&record.daily_steps.to_le_bytes());
            }
            None => bytes.push(NO_ACTIVITY),
        }
        SavedState(bytes)
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        let Some((&VERSION, rest)) = state.0.split_first() else {
            return Err(Error::InvalidSavedState);
        };
        let (device_id, rest) = take_u32(rest)?;
        let (key_count, mut rest) = take_u16(rest)?;
        let mut data_keys = Vec::with_capacity(usize::from(key_count));
        for _ in 0..key_count {
            let (key, tail) = take_u16(rest)?;
            data_keys.push(key);
            rest = tail;
        }
        let (&sleep_algorithm, rest) = rest.split_first().ok_or(Error::InvalidSavedState)?;
        Ok(SyncState {
            watch: BoundWatch {
                device_id: DeviceId(device_id),
                data_keys,
                sleep_algorithm: SleepAlgorithm(sleep_algorithm),
            },
            last_activity: last_activity(rest)?,
        })
    }
}

fn last_activity(bytes: &[u8]) -> Result<Option<ActivityRecord>, Error> {
    match bytes.split_first() {
        Some((&NO_ACTIVITY, [])) => Ok(None),
        Some((&HAS_ACTIVITY, record)) => {
            let (at, rest) = take_u32(record)?;
            let (daily_steps, rest) = take_u32(rest)?;
            rest.is_empty()
                .then_some(Some(ActivityRecord {
                    at: DeviceTime(at),
                    daily_steps,
                }))
                .ok_or(Error::InvalidSavedState)
        }
        _ => Err(Error::InvalidSavedState),
    }
}

fn take_u32(bytes: &[u8]) -> Result<(u32, &[u8]), Error> {
    bytes
        .split_first_chunk::<4>()
        .map(|(value, rest)| (u32::from_le_bytes(*value), rest))
        .ok_or(Error::InvalidSavedState)
}

fn take_u16(bytes: &[u8]) -> Result<(u16, &[u8]), Error> {
    bytes
        .split_first_chunk::<2>()
        .map(|(value, rest)| (u16::from_le_bytes(*value), rest))
        .ok_or(Error::InvalidSavedState)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> SyncState {
        SyncState {
            watch: BoundWatch {
                device_id: DeviceId(0x1234_5678),
                data_keys: vec![0x0502, 0x0503],
                sleep_algorithm: SleepAlgorithm(1),
            },
            last_activity: Some(ActivityRecord {
                at: DeviceTime(849_000_000),
                daily_steps: 4_321,
            }),
        }
    }

    #[test]
    fn writes_the_login_and_last_activity_in_its_byte_layout() {
        assert_eq!(
            state().to_saved_state(),
            SavedState(vec![
                0x02, 0x78, 0x56, 0x34, 0x12, 0x02, 0x00, 0x02, 0x05, 0x03, 0x05, 0x01, 0x01, 0x40,
                0xB6, 0x9A, 0x32, 0xE1, 0x10, 0x00, 0x00,
            ])
        );
    }

    #[test]
    fn reads_back_what_it_saved() {
        assert_eq!(
            SyncState::from_saved_state(&state().to_saved_state()),
            Ok(state())
        );
    }

    #[test]
    fn reads_back_a_login_without_an_activity_record() {
        let without_activity = SyncState {
            last_activity: None,
            ..state()
        };

        assert_eq!(
            SyncState::from_saved_state(&without_activity.to_saved_state()),
            Ok(without_activity)
        );
    }

    #[test]
    fn rejects_a_state_cut_short_inside_the_keys() {
        assert_eq!(
            SyncState::from_saved_state(&SavedState(vec![0x01, 0, 0, 0, 0, 0x02, 0x00, 0x02])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_state_cut_short_before_the_sleep_algorithm() {
        assert_eq!(
            SyncState::from_saved_state(&SavedState(vec![0x02, 0, 0, 0, 0, 0, 0])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_state_of_another_version() {
        assert_eq!(
            SyncState::from_saved_state(&SavedState(vec![0x01, 0, 0, 0, 0, 0, 0, 0x00])),
            Err(Error::InvalidSavedState)
        );
    }
}
