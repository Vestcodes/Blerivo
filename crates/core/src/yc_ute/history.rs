use super::features::{DATED_HISTORY, FeatureBit};
use super::frame::{DATE_LENGTH, date_at};
use super::{Error, FeatureBits};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDate, LocalDateTime, LocalDay, UnixSeconds, UtcOffset};

/// Blocks hold at most twelve readings, the last one stamped at the block's end.
pub(super) const BLOCK_SLOTS: usize = 12;

const LAST_SLOT: u32 = BLOCK_SLOTS as u32 - 1;
const XOR_START: usize = 2;
const MINUTES_PER_HOUR: u32 = 60;
const SECONDS_PER_MINUTE: u32 = 60;
const FIVE_MINUTES: u16 = 5;
const TEN_MINUTES: u16 = 10;

/// Appends the start as yyyy MM dd HH mm when the watch takes one.
pub(super) fn history_request(
    features: &FeatureBits,
    head: &[u8],
    start: LocalDateTime,
) -> Vec<u8> {
    let mut bytes = head.to_vec();
    if features.has(DATED_HISTORY) {
        bytes.extend_from_slice(&start_bytes(start));
    }
    bytes
}

pub(super) fn start_bytes(start: LocalDateTime) -> Vec<u8> {
    let mut bytes = start.year.to_be_bytes().to_vec();
    bytes.extend_from_slice(&[start.month, start.day, start.hour, start.minute]);
    bytes
}

pub(super) fn midnight(date: LocalDate) -> LocalDateTime {
    LocalDateTime {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: 0,
        minute: 0,
        second: 0,
    }
}

/// XOR of every byte from index 2 of each record frame; the end frame carries the expected value.
#[derive(Debug, Default)]
pub(super) struct XorCheck {
    value: u8,
}

impl XorCheck {
    pub(super) fn add(&mut self, frame: &[u8]) {
        self.value = frame
            .iter()
            .skip(XOR_START)
            .fold(self.value, |value, byte| value ^ byte);
    }

    pub(super) fn verify(&self, expected: u8) -> Result<(), Error> {
        if self.value != expected {
            return Err(Error::ChecksumMismatch {
                expected,
                actual: self.value,
            });
        }
        Ok(())
    }
}

/// The hour a block of readings ends at; hour 00 is 24:00 of the day before `date`, the same instant as its 00:00.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockEnd {
    pub date: LocalDate,
    pub hour: u8,
}

impl BlockEnd {
    /// yyyy (u16) MM dd HH.
    pub(super) fn at(frame: &[u8], offset: usize) -> Self {
        let date = date_at(frame, offset);
        BlockEnd {
            date,
            hour: frame[offset + DATE_LENGTH],
        }
    }
}

/// Minutes between the readings of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockStep {
    FiveMinutes,
    TenMinutes,
}

impl BlockStep {
    pub(super) fn five_minutes_with(features: &FeatureBits, bit: FeatureBit) -> Self {
        if features.has(bit) {
            BlockStep::FiveMinutes
        } else {
            BlockStep::TenMinutes
        }
    }

    pub fn minutes(self) -> u16 {
        match self {
            BlockStep::FiveMinutes => FIVE_MINUTES,
            BlockStep::TenMinutes => TEN_MINUTES,
        }
    }
}

/// Reading `index` starts `11 - index` steps before the block's end, where the vendor stamps it, and covers one step.
pub(super) fn block_samples(
    end: BlockEnd,
    step: BlockStep,
    measurements: impl Iterator<Item = Option<Measurement>>,
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let block_end = LocalDay {
        date: end.date,
        offset,
    }
    .instant(u32::from(end.hour) * MINUTES_PER_HOUR)
    .ok_or(InstantOutOfRange)?;
    let step_seconds = u32::from(step.minutes()) * SECONDS_PER_MINUTE;
    (0_u32..)
        .zip(measurements)
        .filter_map(|(index, measurement)| measurement.map(|measurement| (index, measurement)))
        .map(|(index, measurement)| {
            let start = LAST_SLOT
                .checked_sub(index)
                .and_then(|steps| block_end.0.checked_sub(steps * step_seconds))
                .ok_or(InstantOutOfRange)?;
            let end = start.checked_add(step_seconds).ok_or(InstantOutOfRange)?;
            Ok(Sample {
                start: UnixSeconds(start),
                end: UnixSeconds(end),
                measurement,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };

    fn heart_rates(bpm: &[Option<u8>]) -> Vec<Option<Measurement>> {
        bpm.iter()
            .map(|bpm| bpm.map(|bpm| Measurement::HeartRate { bpm }))
            .collect()
    }

    fn first_and_last(first: u8, last: u8) -> Vec<Option<u8>> {
        let mut bpm = vec![None; BLOCK_SLOTS];
        bpm[0] = Some(first);
        bpm[BLOCK_SLOTS - 1] = Some(last);
        bpm
    }

    #[test]
    fn appends_the_start_minute_with_the_dated_history_bit() {
        let start = LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 6,
            minute: 30,
            second: 59,
        };
        let features = FeatureBits::with(&[DATED_HISTORY]);

        assert_eq!(
            history_request(&features, &[0xF7, 0xFA], start),
            vec![0xF7, 0xFA, 0x07, 0xEA, 0x0B, 0x1D, 0x06, 0x1E]
        );
    }

    #[test]
    fn stamps_block_readings_backwards_from_the_block_end() {
        let end = BlockEnd {
            date: NOVEMBER_29_2026,
            hour: 10,
        };
        let readings = heart_rates(&first_and_last(70, 80));

        assert_eq!(
            block_samples(end, BlockStep::FiveMinutes, readings.into_iter(), INDIA),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_923_300),
                    end: UnixSeconds(1_795_923_600),
                    measurement: Measurement::HeartRate { bpm: 70 },
                },
                Sample {
                    start: UnixSeconds(1_795_926_600),
                    end: UnixSeconds(1_795_926_900),
                    measurement: Measurement::HeartRate { bpm: 80 },
                },
            ])
        );
    }

    #[test]
    fn places_an_hour_00_block_before_midnight_of_its_date() {
        let end = BlockEnd {
            date: NOVEMBER_29_2026,
            hour: 0,
        };
        let readings = heart_rates(&[Some(70)]);
        let samples =
            block_samples(end, BlockStep::TenMinutes, readings.into_iter(), INDIA).unwrap();

        assert_eq!(samples[0].start, UnixSeconds(1_795_884_000));
    }

    #[test]
    fn rejects_a_reading_stamped_before_1970() {
        let end = BlockEnd {
            date: LocalDate {
                year: 1970,
                month: 1,
                day: 1,
            },
            hour: 0,
        };
        let utc = UtcOffset { minutes: 0 };

        assert_eq!(
            block_samples(
                end,
                BlockStep::FiveMinutes,
                heart_rates(&[Some(70)]).into_iter(),
                utc
            ),
            Err(InstantOutOfRange)
        );
    }

    #[test]
    fn rejects_a_block_ending_before_1970() {
        let end = BlockEnd {
            date: LocalDate {
                year: 1969,
                month: 12,
                day: 31,
            },
            hour: 23,
        };
        let utc = UtcOffset { minutes: 0 };

        assert_eq!(
            block_samples(
                end,
                BlockStep::FiveMinutes,
                heart_rates(&[]).into_iter(),
                utc
            ),
            Err(InstantOutOfRange)
        );
    }
}
