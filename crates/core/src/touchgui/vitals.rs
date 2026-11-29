use super::bytes::{byte_at, date_at, u16_at, u32_at};
use super::packets::first_items;
use super::{Error, WatchTime};
use crate::long_frame::LongFrame;
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDate, UtcOffset};

const HEALTH_DATA_COMMAND: u16 = 0x0004;
const GET_OPERATION: u8 = 0x00;
const ACKNOWLEDGE_OPERATION: u8 = 0x01;
const REQUEST_PADDING: [u8; 2] = [0x00, 0x00];

const OFFSET_OFFSET: usize = 3;
const ITEM_COUNT_OFFSET: usize = 5;
const HAS_MORE_OFFSET: usize = 13;
const DATE_OFFSET: usize = 14;
const START_TIME_OFFSET: usize = 18;
const ITEMS_OFFSET: usize = 27;
const ITEM_LENGTH: usize = 6;
const MORE_BLOCKS: u8 = 1;
const LOWEST_SCORE: u8 = 1;
const HIGHEST_SCORE: u8 = 100;

/// The long frame data types this module reads; breath training (17) and the GPS and swim types are not decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VitalsType {
    Spo2 = 1,
    Stress = 16,
}

/// History is asked for again while a block reports more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataRange {
    History = 0,
    Today = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Reading {
    pub measured_at: WatchTime,
    pub percent: u8,
    pub bpm: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spo2Block {
    pub date: LocalDate,
    pub has_more: bool,
    pub readings: Vec<Spo2Reading>,
}

impl Spo2Block {
    /// Spot readings, so each sample starts and ends at its reading.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        self.readings
            .iter()
            .map(|reading| {
                let measurement = Measurement::OxygenSaturation {
                    percent: reading.percent,
                };
                spot_sample(reading.measured_at, offset, measurement)
            })
            .collect()
    }
}

fn spot_sample(
    measured_at: WatchTime,
    offset: UtcOffset,
    measurement: Measurement,
) -> Result<Sample, InstantOutOfRange> {
    let at = measured_at.instant(offset).ok_or(InstantOutOfRange)?;
    Ok(Sample {
        start: at,
        end: at,
        measurement,
    })
}

/// `stress` is a 0 to 100 score; the vendor gives no meaning for `extra`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressReading {
    pub measured_at: WatchTime,
    pub stress: u8,
    pub extra: u8,
}

/// The vendor keeps `raw_offset` and `raw_start_time` without stating what they mean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StressBlock {
    pub date: LocalDate,
    pub has_more: bool,
    pub raw_offset: u16,
    pub raw_start_time: u32,
    pub readings: Vec<StressReading>,
}

impl StressBlock {
    /// Spot scores of 1 to 100; 0 is read as no value and a score above 100 is skipped.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        self.readings
            .iter()
            .filter(|reading| LOWEST_SCORE <= reading.stress && reading.stress <= HIGHEST_SCORE)
            .map(|reading| {
                let measurement = Measurement::Stress {
                    score: reading.stress,
                };
                spot_sample(reading.measured_at, offset, measurement)
            })
            .collect()
    }
}

/// Write with `LongFrame::writes(LONG_FRAME_WRITE_LENGTH)` on the sync channel.
pub fn vitals_request(kind: VitalsType, range: DataRange, sequence: u16) -> LongFrame {
    vitals_frame(GET_OPERATION, kind, range, sequence)
}

/// Sent after each block; its reply is not read.
pub fn vitals_acknowledgement(kind: VitalsType, range: DataRange, sequence: u16) -> LongFrame {
    vitals_frame(ACKNOWLEDGE_OPERATION, kind, range, sequence)
}

fn vitals_frame(operation: u8, kind: VitalsType, range: DataRange, sequence: u16) -> LongFrame {
    let payload = [&[operation, kind as u8, range as u8][..], &REQUEST_PADDING].concat();
    LongFrame {
        command: HEALTH_DATA_COMMAND,
        sequence,
        payload,
    }
}

/// The payload of a long frame answering an SpO2 request.
pub fn decode_spo2_block(payload: &[u8]) -> Result<Spo2Block, Error> {
    let readings = block_items(payload)?
        .into_iter()
        .map(
            |[time_0, time_1, time_2, time_3, percent, bpm]| Spo2Reading {
                measured_at: WatchTime(u32::from_le_bytes([time_0, time_1, time_2, time_3])),
                percent,
                bpm,
            },
        )
        .collect();
    Ok(Spo2Block {
        date: date_at(payload, DATE_OFFSET)?,
        has_more: has_more(payload)?,
        readings,
    })
}

/// The payload of a long frame answering a stress request, laid out as SpO2.
pub fn decode_stress_block(payload: &[u8]) -> Result<StressBlock, Error> {
    let readings = block_items(payload)?
        .into_iter()
        .map(
            |[time_0, time_1, time_2, time_3, stress, extra]| StressReading {
                measured_at: WatchTime(u32::from_le_bytes([time_0, time_1, time_2, time_3])),
                stress,
                extra,
            },
        )
        .collect();
    Ok(StressBlock {
        date: date_at(payload, DATE_OFFSET)?,
        has_more: has_more(payload)?,
        raw_offset: u16_at(payload, OFFSET_OFFSET)?,
        raw_start_time: u32_at(payload, START_TIME_OFFSET)?,
        readings,
    })
}

fn has_more(payload: &[u8]) -> Result<bool, Error> {
    Ok(byte_at(payload, HAS_MORE_OFFSET)? == MORE_BLOCKS)
}

fn block_items(payload: &[u8]) -> Result<Vec<[u8; ITEM_LENGTH]>, Error> {
    let item_count = usize::from(u16_at(payload, ITEM_COUNT_OFFSET)?);
    let items = payload.get(ITEMS_OFFSET..).unwrap_or_default();
    first_items::<ITEM_LENGTH>(std::iter::once(items), item_count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;
    use crate::touchgui::LONG_FRAME_WRITE_LENGTH;

    const SPO2_BLOCK: [u8; 45] = [
        0x00, 0x01, 0x01, 0x00, 0x00, 0x03, 0x00, 0x1B, 0x00, 0x12, 0x00, 0x00, 0x00, 0x00, 0xEA,
        0x07, 0x0B, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, 0x87, 0x0B,
        0x6B, 0x61, 0x3D, 0x4C, 0x88, 0x0B, 0x6B, 0x60, 0x3C, 0x78, 0x89, 0x0B, 0x6B, 0x62, 0x3A,
    ];
    const STRESS_BLOCK: [u8; 39] = [
        0x00, 0x10, 0x00, 0x05, 0x00, 0x02, 0x00, 0x1B, 0x00, 0x0C, 0x00, 0x00, 0x00, 0x01, 0xEA,
        0x07, 0x0B, 0x1C, 0x10, 0x0E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x54, 0x44, 0x0B,
        0x6B, 0x23, 0x00, 0x5C, 0x4B, 0x0B, 0x6B, 0x2A, 0x01,
    ];

    fn spo2(seconds: u32, percent: u8, bpm: u8) -> Spo2Reading {
        Spo2Reading {
            measured_at: WatchTime(seconds),
            percent,
            bpm,
        }
    }

    fn stress(seconds: u32, stress: u8, extra: u8) -> StressReading {
        StressReading {
            measured_at: WatchTime(seconds),
            stress,
            extra,
        }
    }

    #[test]
    fn requests_today_spo2_as_the_documented_long_frame() {
        assert_eq!(
            vitals_request(VitalsType::Spo2, DataRange::Today, 2).writes(LONG_FRAME_WRITE_LENGTH),
            Ok(vec![vec![
                0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x04, 0x00, 0x02, 0x00, 0x00, 0x01,
                0x01, 0x00, 0x00, 0xBB, 0xD8
            ]])
        );
    }

    #[test]
    fn acknowledges_a_stress_history_block_with_operation_01() {
        assert_eq!(
            vitals_acknowledgement(VitalsType::Stress, DataRange::History, 2)
                .writes(LONG_FRAME_WRITE_LENGTH),
            Ok(vec![vec![
                0x33, 0xDA, 0xAD, 0xDA, 0xAD, 0x01, 0x10, 0x00, 0x04, 0x00, 0x02, 0x00, 0x01, 0x10,
                0x00, 0x00, 0x00, 0xC9, 0x28
            ]])
        );
    }

    #[test]
    fn decodes_an_spo2_block() {
        assert_eq!(
            decode_spo2_block(&SPO2_BLOCK),
            Ok(Spo2Block {
                date: LocalDate {
                    year: 2026,
                    month: 11,
                    day: 29,
                },
                has_more: false,
                readings: vec![
                    spo2(1_795_917_600, 97, 61),
                    spo2(1_795_917_900, 96, 60),
                    spo2(1_795_918_200, 98, 58),
                ],
            })
        );
    }

    #[test]
    fn turns_spo2_readings_into_instant_samples() {
        let india = UtcOffset { minutes: 330 };
        let samples = decode_spo2_block(&SPO2_BLOCK).unwrap().samples(india);

        assert_eq!(
            samples,
            Ok([
                (1_795_897_800, 97),
                (1_795_898_100, 96),
                (1_795_898_400, 98)
            ]
            .map(|(seconds, percent)| Sample {
                start: UnixSeconds(seconds),
                end: UnixSeconds(seconds),
                measurement: Measurement::OxygenSaturation { percent },
            })
            .to_vec())
        );
    }

    #[test]
    fn rejects_an_spo2_reading_before_1970() {
        let block = Spo2Block {
            readings: vec![spo2(0, 97, 61)],
            ..decode_spo2_block(&SPO2_BLOCK).unwrap()
        };

        assert_eq!(
            block.samples(UtcOffset { minutes: 330 }),
            Err(InstantOutOfRange)
        );
    }

    #[test]
    fn decodes_a_stress_block_with_more_to_come() {
        assert_eq!(
            decode_stress_block(&STRESS_BLOCK),
            Ok(StressBlock {
                date: LocalDate {
                    year: 2026,
                    month: 11,
                    day: 28,
                },
                has_more: true,
                raw_offset: 5,
                raw_start_time: 3600,
                readings: vec![stress(1_795_900_500, 35, 0), stress(1_795_902_300, 42, 1)],
            })
        );
    }

    fn stress_block_of(scores: &[u8]) -> StressBlock {
        StressBlock {
            readings: scores
                .iter()
                .map(|&score| stress(1_795_900_500, score, 0))
                .collect(),
            ..decode_stress_block(&STRESS_BLOCK).unwrap()
        }
    }

    fn scores_of(block: &StressBlock) -> Vec<Measurement> {
        block
            .samples(UtcOffset { minutes: 330 })
            .unwrap()
            .iter()
            .map(|sample| sample.measurement)
            .collect()
    }

    #[test]
    fn turns_stress_scores_into_instant_samples() {
        let block = decode_stress_block(&STRESS_BLOCK).unwrap();

        assert_eq!(
            block.samples(UtcOffset { minutes: 330 }),
            Ok([(1_795_880_700, 35), (1_795_882_500, 42)]
                .map(|(seconds, score)| Sample {
                    start: UnixSeconds(seconds),
                    end: UnixSeconds(seconds),
                    measurement: Measurement::Stress { score },
                })
                .to_vec())
        );
    }

    #[test]
    fn skips_a_stress_score_of_zero() {
        assert_eq!(
            scores_of(&stress_block_of(&[0, 1])),
            vec![Measurement::Stress { score: 1 }]
        );
    }

    #[test]
    fn skips_a_stress_score_above_100() {
        assert_eq!(
            scores_of(&stress_block_of(&[100, 101])),
            vec![Measurement::Stress { score: 100 }]
        );
    }

    #[test]
    fn rejects_a_block_cut_inside_its_items() {
        assert_eq!(
            decode_spo2_block(&SPO2_BLOCK[..44]),
            Err(Error::MissingItems {
                expected: 3,
                actual: 2
            })
        );
    }
}
