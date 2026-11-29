use std::collections::BTreeMap;

use super::{Error, HealthDataType, HealthRecord};
use crate::session::SavedState;
use crate::time::LocalDate;

const PAIRING_ONLY_VERSION: u8 = 1;
const VERSION: u8 = 2;
const BOUND: u8 = 1;
const BOUND_WITH_CHALLENGE: u8 = 2;
const NO_OFFSETS: u8 = 0;
const HAS_OFFSETS: u8 = 1;
const DATE_LENGTH: usize = 4;
const OFFSET_ENTRY_LENGTH: usize = 5;

/// How the watch and this phone were bound before this connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    /// Never bound: the session binds as the vendor app does, which asks the watch to clear its stored data.
    Unbound,
    /// Bound without a challenge.
    Bound,
    /// Bound by answering the watch's 12-byte challenge, which the watch wants answered on every connect.
    BoundWithChallenge,
}

impl Pairing {
    /// None for an unbound watch, which has nothing to keep.
    fn code(self) -> Option<u8> {
        match self {
            Pairing::Unbound => None,
            Pairing::Bound => Some(BOUND),
            Pairing::BoundWithChallenge => Some(BOUND_WITH_CHALLENGE),
        }
    }

    fn from_code(code: u8) -> Result<Self, Error> {
        match code {
            BOUND => Ok(Pairing::Bound),
            BOUND_WITH_CHALLENGE => Ok(Pairing::BoundWithChallenge),
            _ => Err(Error::InvalidSavedState),
        }
    }
}

/// Where today's record of each day-type data type resumes, and the local date that holds, as the vendor app keeps
/// them between syncs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeOffsets {
    date: LocalDate,
    item_offsets: BTreeMap<HealthDataType, u32>,
}

impl ResumeOffsets {
    /// The saved offsets on their own date; none once the local date changed, as the vendor app zeroes them.
    pub(super) fn for_today(saved: Option<ResumeOffsets>, today: LocalDate) -> Self {
        saved
            .filter(|offsets| offsets.date == today)
            .unwrap_or(ResumeOffsets {
                date: today,
                item_offsets: BTreeMap::new(),
            })
    }

    /// The low 16 bits of the saved offset, which is all the start request carries.
    pub(super) fn item_offset(&self, data_type: HealthDataType) -> Option<u16> {
        self.item_offsets.get(&data_type).map(|offset| {
            let [low, high, ..] = offset.to_le_bytes();
            u16::from_le_bytes([low, high])
        })
    }

    pub(super) fn keep(&mut self, record: &HealthRecord) {
        self.item_offsets
            .insert(record.data_type, record.resume_offset());
    }

    pub(super) fn clear(&mut self) {
        self.item_offsets.clear();
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = self.date.year.to_le_bytes().to_vec();
        bytes.extend([self.date.month, self.date.day]);
        for (data_type, offset) in &self.item_offsets {
            bytes.push(data_type.code());
            bytes.extend(offset.to_le_bytes());
        }
        bytes
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let (&[year_low, year_high, month, day], entries) = bytes
            .split_first_chunk::<DATE_LENGTH>()
            .ok_or(Error::InvalidSavedState)?;
        let (entries, []) = entries.as_chunks::<OFFSET_ENTRY_LENGTH>() else {
            return Err(Error::InvalidSavedState);
        };
        let item_offsets = entries
            .iter()
            .map(|&[code, offset @ ..]| (HealthDataType::from(code), u32::from_le_bytes(offset)))
            .collect();
        Ok(ResumeOffsets {
            date: LocalDate {
                year: u16::from_le_bytes([year_low, year_high]),
                month,
                day,
            },
            item_offsets,
        })
    }
}

/// What the app keeps between IDO syncs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncState {
    pub pairing: Pairing,
    /// None in a version-1 state, which kept only the pairing.
    pub resume_offsets: Option<ResumeOffsets>,
}

impl SyncState {
    /// Version 2, the pairing, then 0, or 1, the date (year u16 LE, month, day) and per data type its code and
    /// offset (u32 LE); none while unbound.
    pub fn to_saved_state(&self) -> Option<SavedState> {
        let mut bytes = vec![VERSION, self.pairing.code()?];
        match &self.resume_offsets {
            Some(offsets) => {
                bytes.push(HAS_OFFSETS);
                bytes.extend(offsets.to_bytes());
            }
            None => bytes.push(NO_OFFSETS),
        }
        Some(SavedState(bytes))
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        let (pairing, resume_offsets) = match state.0.as_slice() {
            &[PAIRING_ONLY_VERSION, code] | &[VERSION, code, NO_OFFSETS] => (code, None),
            &[VERSION, code, HAS_OFFSETS, ref offsets @ ..] => {
                (code, Some(ResumeOffsets::from_bytes(offsets)?))
            }
            _ => return Err(Error::InvalidSavedState),
        };
        Ok(SyncState {
            pairing: Pairing::from_code(pairing)?,
            resume_offsets,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex digits"))
            .collect()
    }

    fn offsets() -> ResumeOffsets {
        ResumeOffsets {
            date: NOVEMBER_29_2026,
            item_offsets: BTreeMap::from([
                (HealthDataType::HeartRate, 300),
                (HealthDataType::Spo2, 70_000),
            ]),
        }
    }

    fn state() -> SyncState {
        SyncState {
            pairing: Pairing::Bound,
            resume_offsets: Some(offsets()),
        }
    }

    #[test]
    fn writes_the_pairing_date_and_offsets_by_data_type() {
        assert_eq!(
            state().to_saved_state(),
            Some(SavedState(hex("020101ea070b1d0170110100032c010000")))
        );
    }

    #[test]
    fn reads_back_what_it_saved() {
        assert_eq!(
            state()
                .to_saved_state()
                .map(|saved| SyncState::from_saved_state(&saved)),
            Some(Ok(state()))
        );
    }

    #[test]
    fn reads_back_a_pairing_saved_without_offsets() {
        let without_offsets = SyncState {
            resume_offsets: None,
            ..state()
        };

        assert_eq!(
            without_offsets
                .to_saved_state()
                .map(|saved| SyncState::from_saved_state(&saved)),
            Some(Ok(without_offsets))
        );
    }

    #[test]
    fn reads_a_version_1_pairing_as_one_without_offsets() {
        assert_eq!(
            SyncState::from_saved_state(&SavedState(vec![0x01, 0x02])),
            Ok(SyncState {
                pairing: Pairing::BoundWithChallenge,
                resume_offsets: None,
            })
        );
    }

    #[test]
    fn keeps_nothing_for_an_unbound_watch() {
        let unbound = SyncState {
            pairing: Pairing::Unbound,
            ..state()
        };

        assert_eq!(unbound.to_saved_state(), None);
    }

    #[test]
    fn rejects_a_saved_pairing_it_does_not_know() {
        assert_eq!(
            SyncState::from_saved_state(&SavedState(vec![0x01, 0x09])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_state_of_another_version() {
        assert_eq!(
            SyncState::from_saved_state(&SavedState(vec![0x03, 0x01])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_an_offset_cut_short() {
        assert_eq!(
            SyncState::from_saved_state(&SavedState(hex("020101ea070b1d01701101"))),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_date_cut_short() {
        assert_eq!(
            SyncState::from_saved_state(&SavedState(hex("020101ea070b"))),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn keeps_the_offsets_saved_today() {
        assert_eq!(
            ResumeOffsets::for_today(Some(offsets()), NOVEMBER_29_2026),
            offsets()
        );
    }

    #[test]
    fn drops_the_offsets_once_the_local_date_changed() {
        let december_1 = LocalDate {
            year: 2026,
            month: 12,
            day: 1,
        };

        assert_eq!(
            ResumeOffsets::for_today(Some(offsets()), december_1),
            ResumeOffsets {
                date: december_1,
                item_offsets: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn requests_the_low_16_bits_of_a_saved_offset() {
        assert_eq!(offsets().item_offset(HealthDataType::Spo2), Some(4464));
    }
}
