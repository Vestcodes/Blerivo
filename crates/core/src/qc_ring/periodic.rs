use super::history::later_slots;
use super::{Error, Payload, encode_command_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample, SlotReading, slot_samples};
use crate::time::{LocalDay, MinuteOfDay};

const GET_STRESS_HISTORY: u8 = 0x37;
const GET_HRV_HISTORY: u8 = 0x39;
const NO_READING: u8 = 0;
const HIGHEST_STRESS_SCORE: u8 = 100;
const SLOT_MINUTES: u16 = 30;
const SLOTS_PER_DAY: usize = 48;

/// One day of stress scores or HRV values in slot order, read unsigned where the vendor SDK reads signed bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodicHistory {
    pub day_offset: u8,
    /// The header's slot length, likely minutes; the vendor app ignores it and assumes 30.
    pub interval: u8,
    pub values: Vec<Option<u8>>,
}

impl PeriodicHistory {
    /// Stress scores 1 to 100 in 30-minute slots from local midnight of `day`; the header's interval is unread.
    pub fn stress_samples(&self, day: LocalDay) -> Result<Vec<Sample>, InstantOutOfRange> {
        let scores: Vec<StressSlot> = self
            .values
            .iter()
            .take(SLOTS_PER_DAY)
            .zip((0..).step_by(usize::from(SLOT_MINUTES)))
            .filter_map(|(value, minute)| {
                value
                    .filter(|score| *score <= HIGHEST_STRESS_SCORE)
                    .map(|score| StressSlot {
                        starts_at: MinuteOfDay(minute),
                        score,
                    })
            })
            .collect();
        slot_samples(day, &scores, SLOT_MINUTES)
    }
}

struct StressSlot {
    starts_at: MinuteOfDay,
    score: u8,
}

impl SlotReading for StressSlot {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::Stress { score: self.score }
    }
}

/// Stress scores of the day `day_offset` days back (0 is today).
pub fn stress_history_request(day_offset: u8) -> Vec<u8> {
    encode_command_frame(GET_STRESS_HISTORY, &[day_offset])
        .expect("a one-byte payload always fits a frame")
}

/// HRV values of the day `day_offset` days back; their unit (likely milliseconds) and method are not stated.
pub fn hrv_history_request(day_offset: u8) -> Vec<u8> {
    encode_command_frame(GET_HRV_HISTORY, &[day_offset])
        .expect("a one-byte payload always fits a frame")
}

/// Header: frame count, then interval; frame 1: day offset and 12 slots; later frames: 13 slots; 0 is no reading.
pub fn decode_periodic_history(frames: &[Payload]) -> Result<PeriodicHistory, Error> {
    let [header, first, later @ ..] = frames else {
        return Err(Error::MissingDataFrame);
    };
    let [_, _, interval, ..] = *header;
    let [_, day_offset, first_slots @ ..] = *first;
    let values = first_slots
        .into_iter()
        .chain(later_slots(later))
        .map(|value| (value != NO_READING).then_some(value))
        .collect();
    Ok(PeriodicHistory {
        day_offset,
        interval,
        values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::frame::padded_payload;
    use crate::time::{LocalDate, UnixSeconds, UtcOffset};

    #[test]
    fn requests_todays_stress_as_documented() {
        assert_eq!(
            stress_history_request(0),
            vec![0x37, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x37]
        );
    }

    #[test]
    fn requests_hrv_with_the_day_offset() {
        assert_eq!(
            hrv_history_request(2),
            vec![0x39, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x3B]
        );
    }

    #[test]
    fn reads_the_interval_day_offset_and_slots_across_frames() {
        let frames = [
            padded_payload(&[0, 3, 30]),
            padded_payload(&[1, 2, 40]),
            padded_payload(&[2, 55]),
        ];
        let mut values = vec![None; 25];
        values[0] = Some(40);
        values[12] = Some(55);

        assert_eq!(
            decode_periodic_history(&frames),
            Ok(PeriodicHistory {
                day_offset: 2,
                interval: 30,
                values
            })
        );
    }

    const NOVEMBER_29_2026_IN_INDIA: LocalDay = LocalDay {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        offset: UtcOffset { minutes: 330 },
    };

    fn history(values: Vec<Option<u8>>) -> PeriodicHistory {
        PeriodicHistory {
            day_offset: 0,
            interval: 30,
            values,
        }
    }

    #[test]
    fn places_each_stress_score_thirty_minutes_after_the_last_from_midnight() {
        assert_eq!(
            history(vec![None, Some(40)]).stress_samples(NOVEMBER_29_2026_IN_INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_892_400),
                end: UnixSeconds(1_795_894_200),
                measurement: Measurement::Stress { score: 40 },
            }])
        );
    }

    #[test]
    fn skips_a_stress_score_above_100() {
        assert_eq!(
            history(vec![Some(101)]).stress_samples(NOVEMBER_29_2026_IN_INDIA),
            Ok(Vec::new())
        );
    }

    #[test]
    fn keeps_a_stress_score_of_exactly_100() {
        assert_eq!(
            history(vec![Some(100)])
                .stress_samples(NOVEMBER_29_2026_IN_INDIA)
                .map(|samples| samples.len()),
            Ok(1)
        );
    }

    #[test]
    fn leaves_out_slots_past_the_end_of_the_day() {
        let mut values = vec![None; SLOTS_PER_DAY];
        values.push(Some(50));

        assert_eq!(
            history(values).stress_samples(NOVEMBER_29_2026_IN_INDIA),
            Ok(Vec::new())
        );
    }

    #[test]
    fn rejects_a_reply_without_its_first_data_frame() {
        assert_eq!(
            decode_periodic_history(&[padded_payload(&[0, 1, 30])]),
            Err(Error::MissingDataFrame)
        );
    }
}
