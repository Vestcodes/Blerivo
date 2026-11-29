use super::history::later_slots;
use super::{Error, Payload, encode_command_frame};
use crate::readings::{HeartRateSample, InstantOutOfRange, Sample, slot_samples};
use crate::time::{LocalDay, MinuteOfDay, UnixSeconds, UtcOffset};

const GET_HEART_RATE_HISTORY: u8 = 0x15;
const SLOT_MINUTES: u16 = 5;
const SLOTS_PER_DAY: usize = 288;
const NO_READING: u8 = 0;
const SECONDS_PER_MINUTE: i64 = 60;

/// Seconds since 1970-01-01T00:00:00 on the ring's wall clock, which keeps no time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalSeconds(pub u32);

impl LocalSeconds {
    /// The phone adds its UTC offset before asking the ring.
    pub fn from_instant(instant: UnixSeconds, offset: UtcOffset) -> Option<Self> {
        let local = i64::from(instant.0) + i64::from(offset.minutes) * SECONDS_PER_MINUTE;
        u32::try_from(local).ok().map(LocalSeconds)
    }

    /// The phone subtracts its UTC offset from the times the ring reports.
    pub fn instant(&self, offset: UtcOffset) -> Option<UnixSeconds> {
        let utc = i64::from(self.0) - i64::from(offset.minutes) * SECONDS_PER_MINUTE;
        u32::try_from(utc).ok().map(UnixSeconds)
    }
}

/// One day of 5-minute heart rates from local midnight, and the start time the ring reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartRateDay {
    pub start_time: LocalSeconds,
    pub readings: Vec<HeartRateSample>,
}

impl HeartRateDay {
    /// Anchors each slot on `day`, the day the request asked for.
    pub fn samples(&self, day: LocalDay) -> Result<Vec<Sample>, InstantOutOfRange> {
        slot_samples(day, &self.readings, SLOT_MINUTES)
    }
}

/// All-day heart rate of the day holding `at`; the app sends the current time minus whole days.
pub fn heart_rate_history_request(at: LocalSeconds) -> Vec<u8> {
    encode_command_frame(GET_HEART_RATE_HISTORY, &at.0.to_le_bytes())
        .expect("a four-byte payload always fits a frame")
}

/// Frame 1 holds the start time and 9 slots, later frames 13 each; only 288 slots make a day, and 0 is no reading.
pub fn decode_heart_rate_history(frames: &[Payload]) -> Result<HeartRateDay, Error> {
    let [_, first, later @ ..] = frames else {
        return Err(Error::MissingDataFrame);
    };
    let [_, time_0, time_1, time_2, time_3, first_slots @ ..] = *first;
    let readings = first_slots
        .into_iter()
        .chain(later_slots(later))
        .take(SLOTS_PER_DAY)
        .zip((0..).step_by(usize::from(SLOT_MINUTES)))
        .filter(|(bpm, _)| *bpm != NO_READING)
        .map(|(bpm, minute)| HeartRateSample {
            starts_at: MinuteOfDay(minute),
            bpm,
        })
        .collect();
    Ok(HeartRateDay {
        start_time: LocalSeconds(u32::from_le_bytes([time_0, time_1, time_2, time_3])),
        readings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::frame::padded_payload;
    use crate::readings::Measurement;
    use crate::time::LocalDate;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026_10_05_30_LOCAL: LocalSeconds = LocalSeconds(1_795_946_730);
    const NOVEMBER_29_2026_10_05_30_IN_INDIA: UnixSeconds = UnixSeconds(1_795_926_930);

    #[test]
    fn adds_the_utc_offset_to_reach_ring_time() {
        assert_eq!(
            LocalSeconds::from_instant(NOVEMBER_29_2026_10_05_30_IN_INDIA, INDIA),
            Some(NOVEMBER_29_2026_10_05_30_LOCAL)
        );
    }

    #[test]
    fn subtracts_the_utc_offset_to_leave_ring_time() {
        assert_eq!(
            NOVEMBER_29_2026_10_05_30_LOCAL.instant(INDIA),
            Some(NOVEMBER_29_2026_10_05_30_IN_INDIA)
        );
    }

    #[test]
    fn requests_a_day_with_the_ring_time_little_endian() {
        assert_eq!(
            heart_rate_history_request(NOVEMBER_29_2026_10_05_30_LOCAL),
            vec![
                0x15, 0xEA, 0xF8, 0x0B, 0x6B, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x6D
            ]
        );
    }

    #[test]
    fn reads_the_start_time_and_slots_five_minutes_apart_across_frames() {
        let frames = [
            padded_payload(&[0, 3]),
            padded_payload(&[1, 0xEA, 0xF8, 0x0B, 0x6B, 72, 0, 0, 0, 0, 0, 0, 0, 80]),
            padded_payload(&[2, 90]),
        ];

        assert_eq!(
            decode_heart_rate_history(&frames),
            Ok(HeartRateDay {
                start_time: NOVEMBER_29_2026_10_05_30_LOCAL,
                readings: vec![
                    HeartRateSample {
                        starts_at: MinuteOfDay(0),
                        bpm: 72
                    },
                    HeartRateSample {
                        starts_at: MinuteOfDay(40),
                        bpm: 80
                    },
                    HeartRateSample {
                        starts_at: MinuteOfDay(45),
                        bpm: 90
                    },
                ]
            })
        );
    }

    #[test]
    fn keeps_only_the_288_slots_of_one_day() {
        let mut frames = vec![padded_payload(&[0, 24]), [60; 14]];
        frames.extend((2..24).map(|index| {
            let mut frame = [60; 14];
            frame[0] = index;
            frame
        }));

        assert_eq!(
            decode_heart_rate_history(&frames).map(|day| day.readings.len()),
            Ok(288)
        );
    }

    #[test]
    fn rejects_a_reply_without_its_first_data_frame() {
        assert_eq!(
            decode_heart_rate_history(&[padded_payload(&[0, 1])]),
            Err(Error::MissingDataFrame)
        );
    }

    #[test]
    fn anchors_five_minute_slots_on_the_requested_day() {
        let day = HeartRateDay {
            start_time: NOVEMBER_29_2026_10_05_30_LOCAL,
            readings: vec![HeartRateSample {
                starts_at: MinuteOfDay(40),
                bpm: 80,
            }],
        };
        let november_29 = LocalDay {
            date: LocalDate {
                year: 2026,
                month: 11,
                day: 29,
            },
            offset: INDIA,
        };

        assert_eq!(
            day.samples(november_29),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_893_000),
                end: UnixSeconds(1_795_893_300),
                measurement: Measurement::HeartRate { bpm: 80 },
            }])
        );
    }
}
