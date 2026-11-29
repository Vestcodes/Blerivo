use super::Error;
use super::fitness_id::{DataType, FitnessId, ID_LENGTH};
use crate::readings::{Measurement, Sample, joules_from_kilocalories};
use crate::time::UnixSeconds;

const TRANSFER_HEADER_LENGTH: usize = 4;
const FIRST_PART: u16 = 1;
const CALORIES_LENGTH: usize = 2;
const TIME_LENGTH: usize = 4;

/// Where a report keeps the fields a reading needs, by the sport types the vendor groups.
struct ReportLayout {
    started_at: usize,
    ended_at: usize,
    distance: Option<usize>,
    calories: usize,
}

const OUTDOOR_REPORT: ReportLayout = ReportLayout {
    started_at: 12,
    ended_at: 16,
    distance: Some(24),
    calories: 28,
};
const INDOOR_RUN_REPORT: ReportLayout = ReportLayout {
    started_at: 11,
    ended_at: 15,
    distance: Some(23),
    calories: 27,
};
const CYCLING_REPORT: ReportLayout = OUTDOOR_REPORT;
const OTHER_SPORT_REPORT: ReportLayout = ReportLayout {
    started_at: 10,
    ended_at: 14,
    distance: None,
    calories: 22,
};

impl ReportLayout {
    /// Sport types outside the four groups, such as swimming, have no documented layout.
    fn of_sport_type(sport_type: u16) -> Option<&'static ReportLayout> {
        match sport_type {
            1 | 2 | 4 | 5 | 13..=20 => Some(&OUTDOOR_REPORT),
            3 | 37 | 38 => Some(&INDOOR_RUN_REPORT),
            6 | 124 => Some(&CYCLING_REPORT),
            7..=12 | 21..=36 | 39..=123 | 125..=133 => Some(&OTHER_SPORT_REPORT),
            _ => None,
        }
    }

    fn longest_field_end(&self) -> usize {
        let distance_end = self.distance.map_or(0, |offset| offset + TIME_LENGTH);
        (self.calories + CALORIES_LENGTH).max(distance_end)
    }
}

/// Whether the watch can report this sport type's workout.
pub(super) fn has_report_layout(sport_type: u16) -> bool {
    ReportLayout::of_sport_type(sport_type).is_some()
}

/// Joins the transfers of one sport record: `[parts u16 LE][part u16 LE][data]` each.
#[derive(Debug, Default)]
pub(super) struct RecordAssembler {
    data: Vec<u8>,
}

impl RecordAssembler {
    /// The whole record once its last part is in.
    pub(super) fn push(&mut self, transfer: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        let Some((header, data)) = transfer.split_first_chunk::<TRANSFER_HEADER_LENGTH>() else {
            return Err(Error::SportRecordTooShort {
                length: transfer.len(),
                minimum: TRANSFER_HEADER_LENGTH,
            });
        };
        let [parts_low, parts_high, part_low, part_high] = *header;
        let parts = u16::from_le_bytes([parts_low, parts_high]);
        let part = u16::from_le_bytes([part_low, part_high]);
        if part <= FIRST_PART {
            self.data.clear();
        }
        self.data.extend_from_slice(data);
        Ok((part >= parts).then(|| std::mem::take(&mut self.data)))
    }
}

/// What a finished workout says about its distance and energy, over its start and end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WorkoutReport {
    started_at: UnixSeconds,
    ended_at: UnixSeconds,
    distance_meters: Option<u32>,
    kilocalories: u16,
}

impl WorkoutReport {
    /// `None` for a record that is not a report, or whose sport type has no documented layout.
    pub(super) fn decode(record: &[u8]) -> Result<Option<Self>, Error> {
        let Some((id, _)) = record.split_first_chunk::<ID_LENGTH>() else {
            return Err(Error::SportRecordTooShort {
                length: record.len(),
                minimum: ID_LENGTH,
            });
        };
        let id = FitnessId::from_bytes(*id);
        let Some(layout) = ReportLayout::of_sport_type(id.sport_type()) else {
            return Ok(None);
        };
        if id.data_type() != DataType::Report {
            return Ok(None);
        }
        if record.len() < layout.longest_field_end() {
            return Err(Error::SportRecordTooShort {
                length: record.len(),
                minimum: layout.longest_field_end(),
            });
        }
        let started_at = seconds_at(record, layout.started_at);
        let ended_at = seconds_at(record, layout.ended_at);
        if ended_at < started_at {
            return Err(Error::WorkoutEndsBeforeItStarts);
        }
        Ok(Some(WorkoutReport {
            started_at,
            ended_at,
            distance_meters: layout.distance.map(|offset| u32_at(record, offset)),
            kilocalories: u16::from_le_bytes([
                record[layout.calories],
                record[layout.calories + 1],
            ]),
        }))
    }

    /// A zero is how the watch says it has no value, so it is not a reading.
    pub(super) fn samples(&self) -> Vec<Sample> {
        let distance = self
            .distance_meters
            .filter(|meters| *meters > 0)
            .map(|meters| Measurement::Distance { meters });
        let energy = Some(self.kilocalories)
            .filter(|kilocalories| *kilocalories > 0)
            .map(|kilocalories| Measurement::ActiveEnergy {
                joules: joules_from_kilocalories(u32::from(kilocalories)),
            });
        [distance, energy]
            .into_iter()
            .flatten()
            .map(|measurement| Sample {
                start: self.started_at,
                end: self.ended_at,
                measurement,
            })
            .collect()
    }
}

fn seconds_at(record: &[u8], offset: usize) -> UnixSeconds {
    UnixSeconds(u32_at(record, offset))
}

fn u32_at(record: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        record[offset],
        record[offset + 1],
        record[offset + 2],
        record[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A running report (sport type 1, outdoor group) of 5 km and 312 kcal from 1_794_727_424 to 1_794_729_224.
    fn outdoor_report() -> Vec<u8> {
        let mut record = vec![0x00, 0x5E, 0xF9, 0x6A, 0x16, 0x00, 0x85];
        record.extend([0, 0, 0, 0, 0]);
        record.extend(1_794_727_424u32.to_le_bytes());
        record.extend(1_794_729_224u32.to_le_bytes());
        record.extend(1_800u32.to_le_bytes());
        record.extend(5_000u32.to_le_bytes());
        record.extend(312u16.to_le_bytes());
        record.extend([0; 8]);
        record
    }

    fn with_sport_type(mut record: Vec<u8>, version: u8, flags: u8) -> Vec<u8> {
        record[5] = version;
        record[6] = flags;
        record
    }

    fn sample(measurement: Measurement) -> Sample {
        Sample {
            start: UnixSeconds(1_794_727_424),
            end: UnixSeconds(1_794_729_224),
            measurement,
        }
    }

    #[test]
    fn reads_distance_and_energy_of_an_outdoor_report() {
        assert_eq!(
            WorkoutReport::decode(&outdoor_report())
                .map(|report| report.map(|report| report.samples())),
            Ok(Some(vec![
                sample(Measurement::Distance { meters: 5_000 }),
                sample(Measurement::ActiveEnergy { joules: 1_305_408 }),
            ]))
        );
    }

    #[test]
    fn reads_an_indoor_run_report_one_byte_earlier() {
        let mut record = vec![0x00, 0x5E, 0xF9, 0x6A, 0x16, 0x00, 0x8D];
        record.extend([0, 0, 0, 0]);
        record.extend(1_794_727_424u32.to_le_bytes());
        record.extend(1_794_729_224u32.to_le_bytes());
        record.extend(1_800u32.to_le_bytes());
        record.extend(2_500u32.to_le_bytes());
        record.extend(150u16.to_le_bytes());

        assert_eq!(
            WorkoutReport::decode(&record).map(|report| report.map(|report| report.samples())),
            Ok(Some(vec![
                sample(Measurement::Distance { meters: 2_500 }),
                sample(Measurement::ActiveEnergy { joules: 627_600 }),
            ]))
        );
    }

    #[test]
    fn reads_only_energy_for_a_sport_without_distance() {
        let mut record = vec![0x00, 0x5E, 0xF9, 0x6A, 0x16, 0x00, 0x9D];
        record.extend([0, 0, 0]);
        record.extend(1_794_727_424u32.to_le_bytes());
        record.extend(1_794_729_224u32.to_le_bytes());
        record.extend(1_800u32.to_le_bytes());
        record.extend(200u16.to_le_bytes());

        assert_eq!(
            WorkoutReport::decode(&record).map(|report| report.map(|report| report.samples())),
            Ok(Some(vec![sample(Measurement::ActiveEnergy {
                joules: 836_800
            })]))
        );
    }

    #[test]
    fn skips_a_zero_distance_and_a_zero_energy() {
        let mut record = outdoor_report();
        record[24..28].copy_from_slice(&0u32.to_le_bytes());
        record[28..30].copy_from_slice(&0u16.to_le_bytes());

        assert_eq!(
            WorkoutReport::decode(&record).map(|report| report.map(|report| report.samples())),
            Ok(Some(Vec::new()))
        );
    }

    #[test]
    fn ignores_a_record_that_is_not_a_report() {
        assert_eq!(
            WorkoutReport::decode(&with_sport_type(outdoor_report(), 0x00, 0x84)),
            Ok(None)
        );
    }

    #[test]
    fn ignores_a_report_of_a_sport_type_without_a_layout() {
        assert_eq!(
            WorkoutReport::decode(&with_sport_type(outdoor_report(), 0x80, 0x85)),
            Ok(None)
        );
    }

    #[test]
    fn rejects_a_report_that_ends_before_the_calories() {
        assert_eq!(
            WorkoutReport::decode(&outdoor_report()[..29]),
            Err(Error::SportRecordTooShort {
                length: 29,
                minimum: 30
            })
        );
    }

    #[test]
    fn rejects_a_record_shorter_than_its_id() {
        assert_eq!(
            WorkoutReport::decode(&[0; 6]),
            Err(Error::SportRecordTooShort {
                length: 6,
                minimum: 7
            })
        );
    }

    #[test]
    fn rejects_a_workout_that_ends_before_it_starts() {
        let mut record = outdoor_report();
        record[16..20].copy_from_slice(&1_794_727_000u32.to_le_bytes());

        assert_eq!(
            WorkoutReport::decode(&record),
            Err(Error::WorkoutEndsBeforeItStarts)
        );
    }

    #[test]
    fn names_the_sport_types_with_a_layout() {
        assert_eq!(
            [1, 3, 6, 7, 133, 0, 134, 200].map(has_report_layout),
            [true, true, true, true, true, false, false, false]
        );
    }

    #[test]
    fn returns_a_record_sent_in_one_transfer() {
        assert_eq!(
            RecordAssembler::default().push(&[1, 0, 1, 0, 0xAA, 0xBB]),
            Ok(Some(vec![0xAA, 0xBB]))
        );
    }

    #[test]
    fn joins_a_record_sent_in_two_transfers() {
        let mut assembler = RecordAssembler::default();
        let first = assembler.push(&[2, 0, 1, 0, 0xAA]);
        let second = assembler.push(&[2, 0, 2, 0, 0xBB]);

        assert_eq!((first, second), (Ok(None), Ok(Some(vec![0xAA, 0xBB]))));
    }

    #[test]
    fn starts_over_when_a_first_part_arrives_again() {
        let mut assembler = RecordAssembler::default();
        let _ = assembler.push(&[2, 0, 1, 0, 0xAA]);
        let _ = assembler.push(&[2, 0, 1, 0, 0xCC]);

        assert_eq!(
            assembler.push(&[2, 0, 2, 0, 0xDD]),
            Ok(Some(vec![0xCC, 0xDD]))
        );
    }

    #[test]
    fn rejects_a_transfer_without_its_part_header() {
        assert_eq!(
            RecordAssembler::default().push(&[1, 0, 1]),
            Err(Error::SportRecordTooShort {
                length: 3,
                minimum: 4
            })
        );
    }
}
