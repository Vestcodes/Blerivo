use super::bcd::from_bcd;
use super::{Error, Payload, encode_command_frame};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, SlotReading, joules_from_calories, slot_samples,
};
use crate::time::{LocalDate, LocalDay, MinuteOfDay, UtcOffset};

const GET_STEPS: u8 = 0x43;
/// Always sent as 0f; that it means 15 minutes per slot is a guess.
const STEPS_REQUEST_CONSTANT: u8 = 0x0F;
const FIRST_SLOT: u8 = 0x00;
const LAST_SLOT: u8 = 0x5F;
const NO_DATA: u8 = 0xFF;
const HEADER: u8 = 0xF0;
const SLOTS_PER_DAY: u8 = 96;
const SLOT_MINUTES: u16 = 15;
const YEAR_EPOCH: u16 = 2000;

/// One quarter hour of activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepRecord {
    pub date: LocalDate,
    pub starts_at: MinuteOfDay,
    pub steps: u16,
    /// Thousandths of a kilocalorie.
    pub calories: u16,
    /// Metres.
    pub distance: u16,
}

impl SlotReading for StepRecord {
    fn starts_at(&self) -> MinuteOfDay {
        self.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::StepCount(u32::from(self.steps))
    }
}

/// The record's energy, which covers the same quarter hour as its steps.
struct QuarterHourEnergy(StepRecord);

impl SlotReading for QuarterHourEnergy {
    fn starts_at(&self) -> MinuteOfDay {
        self.0.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::ActiveEnergy {
            joules: joules_from_calories(u32::from(self.0.calories)),
        }
    }
}

/// The record's distance, which covers the same quarter hour as its steps.
struct QuarterHourDistance(StepRecord);

impl SlotReading for QuarterHourDistance {
    fn starts_at(&self) -> MinuteOfDay {
        self.0.starts_at
    }

    fn measurement(&self) -> Measurement {
        Measurement::Distance {
            meters: u32::from(self.0.distance),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepFrame {
    NoData,
    Header,
    Record { record: StepRecord, is_last: bool },
}

/// Every quarter hour of the day `day_offset` days back (0 is today).
pub fn steps_request(day_offset: u8) -> Vec<u8> {
    encode_command_frame(
        GET_STEPS,
        &[day_offset, STEPS_REQUEST_CONSTANT, FIRST_SLOT, LAST_SLOT],
    )
    .expect("a four-byte payload always fits a frame")
}

/// The first frame is FF (no data) or F0 (a header); records follow until one's index is its count minus one.
pub fn decode_step_frame(payload: &Payload) -> Result<StepFrame, Error> {
    match payload[0] {
        NO_DATA => Ok(StepFrame::NoData),
        HEADER => Ok(StepFrame::Header),
        _ => decode_step_record(payload),
    }
}

/// BCD date, quarter-hour index, record index and count, then calories, steps and distance as u16 LE.
fn decode_step_record(payload: &Payload) -> Result<StepFrame, Error> {
    let [
        year,
        month,
        day,
        time_index,
        index,
        count,
        calories_0,
        calories_1,
        steps_0,
        steps_1,
        distance_0,
        distance_1,
        ..,
    ] = *payload;
    if time_index >= SLOTS_PER_DAY {
        return Err(Error::InvalidTimeIndex { index: time_index });
    }
    let record = StepRecord {
        date: LocalDate {
            year: YEAR_EPOCH + u16::from(from_bcd(year)?),
            month: from_bcd(month)?,
            day: from_bcd(day)?,
        },
        starts_at: MinuteOfDay(u16::from(time_index) * SLOT_MINUTES),
        steps: u16::from_le_bytes([steps_0, steps_1]),
        calories: u16::from_le_bytes([calories_0, calories_1]),
        distance: u16::from_le_bytes([distance_0, distance_1]),
    };
    Ok(StepFrame::Record {
        record,
        is_last: index >= count.saturating_sub(1),
    })
}

/// Anchors each quarter hour's steps, energy and distance on its record's own date.
pub fn step_samples(
    records: &[StepRecord],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .map(|record| {
            let day = LocalDay {
                date: record.date,
                offset,
            };
            let mut samples = slot_samples(day, std::slice::from_ref(record), SLOT_MINUTES)?;
            samples.extend(slot_samples(
                day,
                &[QuarterHourEnergy(*record)],
                SLOT_MINUTES,
            )?);
            samples.extend(slot_samples(
                day,
                &[QuarterHourDistance(*record)],
                SLOT_MINUTES,
            )?);
            Ok(samples)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|days| days.concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::frame::padded_payload;
    use crate::time::UnixSeconds;

    const NOVEMBER_29_EIGHT_AM: StepRecord = StepRecord {
        date: LocalDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        starts_at: MinuteOfDay(480),
        steps: 100,
        calories: 1_000,
        distance: 70,
    };

    const EIGHT_AM_RECORD: [u8; 12] = [
        0x26, 0x11, 0x29, 32, 1, 3, 0xE8, 0x03, 0x64, 0x00, 0x46, 0x00,
    ];

    fn record_frame(index: u8, count: u8) -> Payload {
        let mut payload = padded_payload(&EIGHT_AM_RECORD);
        payload[4] = index;
        payload[5] = count;
        payload
    }

    #[test]
    fn builds_the_documented_request_for_today() {
        assert_eq!(
            steps_request(0),
            vec![
                0x43, 0x00, 0x0F, 0x00, 0x5F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xB1
            ]
        );
    }

    #[test]
    fn reads_ff_as_no_data() {
        assert_eq!(
            decode_step_frame(&padded_payload(&[0xFF])),
            Ok(StepFrame::NoData)
        );
    }

    #[test]
    fn reads_f0_as_the_header() {
        assert_eq!(
            decode_step_frame(&padded_payload(&[0xF0, 0x26])),
            Ok(StepFrame::Header)
        );
    }

    #[test]
    fn decodes_a_quarter_hour_record() {
        assert_eq!(
            decode_step_frame(&record_frame(1, 3)),
            Ok(StepFrame::Record {
                record: NOVEMBER_29_EIGHT_AM,
                is_last: false
            })
        );
    }

    #[test]
    fn marks_the_record_whose_index_is_count_minus_one_as_last() {
        let frame = decode_step_frame(&record_frame(2, 3));

        assert!(matches!(frame, Ok(StepFrame::Record { is_last: true, .. })));
    }

    #[test]
    fn rejects_a_quarter_hour_index_past_95() {
        let mut payload = record_frame(1, 3);
        payload[3] = 96;

        assert_eq!(
            decode_step_frame(&payload),
            Err(Error::InvalidTimeIndex { index: 96 })
        );
    }

    #[test]
    fn anchors_each_quarter_hour_on_its_own_records_date() {
        let november_28_eight_am = StepRecord {
            date: LocalDate {
                day: 28,
                ..NOVEMBER_29_EIGHT_AM.date
            },
            ..NOVEMBER_29_EIGHT_AM
        };
        let records = [november_28_eight_am, NOVEMBER_29_EIGHT_AM];

        let starts = step_samples(&records, UtcOffset { minutes: 330 }).map(|samples| {
            samples
                .iter()
                .map(|sample| sample.start.0)
                .collect::<Vec<_>>()
        });

        assert_eq!(
            starts,
            Ok(vec![
                1_795_833_000,
                1_795_833_000,
                1_795_833_000,
                1_795_919_400,
                1_795_919_400,
                1_795_919_400
            ])
        );
    }

    #[test]
    fn keeps_a_quarter_hours_metres_unscaled() {
        assert_eq!(
            step_samples(&[NOVEMBER_29_EIGHT_AM], UtcOffset { minutes: 330 })
                .map(|samples| samples[2]),
            Ok(Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_920_300),
                measurement: Measurement::Distance { meters: 70 },
            })
        );
    }

    #[test]
    fn turns_a_quarter_hours_thousandths_of_a_kilocalorie_into_joules() {
        let record = StepRecord {
            calories: 1_500,
            ..NOVEMBER_29_EIGHT_AM
        };

        assert_eq!(
            step_samples(&[record], UtcOffset { minutes: 330 }).map(|samples| samples[1]),
            Ok(Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_920_300),
                measurement: Measurement::ActiveEnergy { joules: 6276 },
            })
        );
    }

    #[test]
    fn rejects_a_date_that_is_not_bcd() {
        let mut payload = record_frame(1, 3);
        payload[1] = 0x1A;

        assert_eq!(
            decode_step_frame(&payload),
            Err(Error::InvalidBcd { byte: 0x1A })
        );
    }
}
