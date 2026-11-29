use super::Error;
use crate::session::SavedState;
use crate::time::LocalDate;

const VERSION: u8 = 1;
const JANUARY: u8 = 1;
const DECEMBER: u8 = 12;
const FIRST_DAY: u8 = 1;
const LAST_DAY: u8 = 31;

/// The local date of the last finished sync; the next sync reads from local midnight the day before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncCheckpoint(pub LocalDate);

impl SyncCheckpoint {
    /// Version, year (u16 LE), month, day.
    pub fn to_saved_state(self) -> SavedState {
        let [year_low, year_high] = self.0.year.to_le_bytes();
        SavedState(vec![VERSION, year_low, year_high, self.0.month, self.0.day])
    }

    pub fn from_saved_state(state: &SavedState) -> Result<Self, Error> {
        match state.0[..] {
            [
                VERSION,
                year_low,
                year_high,
                month @ JANUARY..=DECEMBER,
                day @ FIRST_DAY..=LAST_DAY,
            ] => Ok(SyncCheckpoint(LocalDate {
                year: u16::from_le_bytes([year_low, year_high]),
                month,
                day,
            })),
            _ => Err(Error::InvalidSavedState),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026: SyncCheckpoint = SyncCheckpoint(LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    });

    #[test]
    fn writes_the_checkpoint_in_its_byte_layout() {
        assert_eq!(
            NOVEMBER_29_2026.to_saved_state(),
            SavedState(vec![0x01, 0xEA, 0x07, 0x0B, 0x1D])
        );
    }

    #[test]
    fn reads_back_what_it_saved() {
        assert_eq!(
            SyncCheckpoint::from_saved_state(&NOVEMBER_29_2026.to_saved_state()),
            Ok(NOVEMBER_29_2026)
        );
    }

    #[test]
    fn rejects_a_state_of_another_version() {
        assert_eq!(
            SyncCheckpoint::from_saved_state(&SavedState(vec![0x02, 0xEA, 0x07, 0x0B, 0x1D])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_month_past_december() {
        assert_eq!(
            SyncCheckpoint::from_saved_state(&SavedState(vec![0x01, 0xEA, 0x07, 0x0D, 0x1D])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_day_past_the_31st() {
        assert_eq!(
            SyncCheckpoint::from_saved_state(&SavedState(vec![0x01, 0xEA, 0x07, 0x0B, 0x20])),
            Err(Error::InvalidSavedState)
        );
    }

    #[test]
    fn rejects_a_state_cut_short() {
        assert_eq!(
            SyncCheckpoint::from_saved_state(&SavedState(vec![0x01, 0xEA, 0x07, 0x0B])),
            Err(Error::InvalidSavedState)
        );
    }
}
