use super::Error;
use super::commands::{BoundWatch, DeviceId, SleepAlgorithm};
use super::records::{ActivityRecord, DailyTotals, DeviceTime};
use crate::session::SavedState;

const VERSION: u8 = 3;
const STEPS_ONLY_VERSION: u8 = 2;
const NO_ACTIVITY: u8 = 0;
const HAS_STEPS_ONLY: u8 = 1;
const HAS_STEPS_AND_TOTALS: u8 = 2;

/// What the app keeps between SMA syncs: the login the bind returned and where the day's step total stood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncState {
    pub watch: BoundWatch,
    pub last_activity: Option<ActivityRecord>,
}

impl SyncState {
    /// Version, device id (u32 LE), key count (u16 LE), keys (u16 LE), sleep algorithm, then 0 for no activity
    /// record, 1 and its time and steps, or 2 and its time, steps, calories and distance (u32 and i32 LE).
    /// Version 2 states, which never carry a 2, still read.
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
            Some(record) => push_activity(&mut bytes, record),
            None => bytes.push(NO_ACTIVITY),
        }
        SavedState(bytes)
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        let Some((&version, rest)) = state.0.split_first() else {
            return Err(Error::InvalidSavedState);
        };
        if version != VERSION && version != STEPS_ONLY_VERSION {
            return Err(Error::InvalidSavedState);
        }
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

fn push_activity(bytes: &mut Vec<u8>, record: ActivityRecord) {
    let tag = match record.daily_totals {
        Some(_) => HAS_STEPS_AND_TOTALS,
        None => HAS_STEPS_ONLY,
    };
    bytes.push(tag);
    bytes.extend_from_slice(&record.at.0.to_le_bytes());
    bytes.extend_from_slice(&record.daily_steps.to_le_bytes());
    if let Some(totals) = record.daily_totals {
        bytes.extend_from_slice(&totals.calories.to_le_bytes());
        bytes.extend_from_slice(&totals.distance.to_le_bytes());
    }
}

fn last_activity(bytes: &[u8]) -> Result<Option<ActivityRecord>, Error> {
    match bytes.split_first() {
        Some((&NO_ACTIVITY, [])) => Ok(None),
        Some((&HAS_STEPS_ONLY, record)) => steps_only_record(record).map(Some),
        Some((&HAS_STEPS_AND_TOTALS, record)) => record_with_totals(record).map(Some),
        _ => Err(Error::InvalidSavedState),
    }
}

fn steps_only_record(bytes: &[u8]) -> Result<ActivityRecord, Error> {
    let (at, daily_steps, rest) = take_time_and_steps(bytes)?;
    rest.is_empty()
        .then_some(ActivityRecord {
            at,
            daily_steps,
            daily_totals: None,
        })
        .ok_or(Error::InvalidSavedState)
}

fn record_with_totals(bytes: &[u8]) -> Result<ActivityRecord, Error> {
    let (at, daily_steps, rest) = take_time_and_steps(bytes)?;
    let (calories, rest) = take_i32(rest)?;
    let (distance, rest) = take_i32(rest)?;
    rest.is_empty()
        .then_some(ActivityRecord {
            at,
            daily_steps,
            daily_totals: Some(DailyTotals { calories, distance }),
        })
        .ok_or(Error::InvalidSavedState)
}

fn take_time_and_steps(bytes: &[u8]) -> Result<(DeviceTime, u32, &[u8]), Error> {
    let (at, rest) = take_u32(bytes)?;
    let (daily_steps, rest) = take_u32(rest)?;
    Ok((DeviceTime(at), daily_steps, rest))
}

fn take_i32(bytes: &[u8]) -> Result<(i32, &[u8]), Error> {
    bytes
        .split_first_chunk::<4>()
        .map(|(value, rest)| (i32::from_le_bytes(*value), rest))
        .ok_or(Error::InvalidSavedState)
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
                daily_totals: Some(DailyTotals {
                    calories: 250_000,
                    distance: 8_000_000,
                }),
            }),
        }
    }

    #[test]
    fn writes_the_login_and_last_activity_in_its_byte_layout() {
        assert_eq!(
            state().to_saved_state(),
            SavedState(vec![
                0x03, 0x78, 0x56, 0x34, 0x12, 0x02, 0x00, 0x02, 0x05, 0x03, 0x05, 0x01, 0x02, 0x40,
                0xB6, 0x9A, 0x32, 0xE1, 0x10, 0x00, 0x00, 0x90, 0xD0, 0x03, 0x00, 0x00, 0x12, 0x7A,
                0x00,
            ])
        );
    }

    #[test]
    fn reads_back_an_activity_record_without_totals() {
        let without_totals = SyncState {
            last_activity: state().last_activity.map(|record| ActivityRecord {
                daily_totals: None,
                ..record
            }),
            ..state()
        };

        assert_eq!(
            SyncState::from_saved_state(&without_totals.to_saved_state()),
            Ok(without_totals)
        );
    }

    #[test]
    fn reads_a_state_saved_before_the_totals_were_kept() {
        let version_two = SavedState(vec![
            0x02, 0x78, 0x56, 0x34, 0x12, 0x02, 0x00, 0x02, 0x05, 0x03, 0x05, 0x01, 0x01, 0x40,
            0xB6, 0x9A, 0x32, 0xE1, 0x10, 0x00, 0x00,
        ]);

        assert_eq!(
            SyncState::from_saved_state(&version_two).map(|state| state.last_activity),
            Ok(Some(ActivityRecord {
                at: DeviceTime(849_000_000),
                daily_steps: 4_321,
                daily_totals: None,
            }))
        );
    }

    #[test]
    fn rejects_totals_cut_short() {
        let mut saved = state().to_saved_state().0;
        saved.pop();

        assert_eq!(
            SyncState::from_saved_state(&SavedState(saved)),
            Err(Error::InvalidSavedState)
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
