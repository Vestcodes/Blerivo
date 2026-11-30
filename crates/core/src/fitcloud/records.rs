use super::clock::{RecordTime, unpack_date, unpack_time};
use super::{DeviceInfo, Error, Feature};
use crate::readings::SleepStage;
use crate::time::{LocalDate, LocalDateTime};

const BLOCK_HEADER_LENGTH: usize = 8;
const ECG_SAMPLE_LENGTH: usize = 2;
const MILLISECONDS_PER_SECOND: u16 = 1_000;
const UNSET_INTERVAL_SAMPLE_RATE_HZ: u16 = 100;
const BYTE_RECORD_LENGTH: usize = 1;
const TIMED_SLEEP_RECORD_LENGTH: usize = 5;
const EVENING_SLEEP_DAY_START_MINUTE: u32 = 20 * 60;
const AFTERNOON_SLEEP_DAY_START_MINUTE: u32 = 13 * 60;
pub(super) const MEASURED_RECORD_LENGTH: usize = 5;
const BLOOD_PRESSURE_RECORD_LENGTH: usize = 2;
const TEMPERATURE_RECORD_LENGTH: usize = 4;
const MEASURED_BLOOD_PRESSURE_LENGTH: usize = 6;
const MEASURED_BLOOD_PRESSURE_WITH_EXTRA_BYTE_LENGTH: usize = 7;
const MEASURED_TEMPERATURE_LENGTH: usize = 8;
const PACKED_TIME_LENGTH: usize = 4;
const STEPS_ONLY_LENGTH: usize = 2;
const WITH_DISTANCE_AND_CALORIES_LENGTH: usize = 6;
const WITH_ACTIVE_MINUTES_LENGTH: usize = 8;
const DISTANCE_OFFSET: usize = 2;
const CALORIES_OFFSET: usize = 4;
const ACTIVE_MINUTES_OFFSET: usize = 6;
const NO_READING: u8 = 0;
const TIMED_AWAKE: u8 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateRecord {
    pub at: RecordTime,
    pub bpm: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Record {
    pub at: RecordTime,
    pub percent: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressRecord {
    pub at: RecordTime,
    pub score: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RespirationRecord {
    pub at: RecordTime,
    pub breaths_per_minute: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BloodPressureRecord {
    pub at: RecordTime,
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
}

/// Temperatures in hundredths of a degree Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemperatureRecord {
    pub at: RecordTime,
    pub wrist_centi_celsius: i16,
    pub body_centi_celsius: i16,
}

/// Heart-rate history (type 3); a zero byte is an interval without a reading.
pub fn decode_heart_rate_history(stream: &[u8]) -> Result<Vec<HeartRateRecord>, Error> {
    Ok(byte_readings(stream)?
        .map(|(at, bpm)| HeartRateRecord { at, bpm })
        .collect())
}

/// SpO2 history (type 4); a zero byte is an interval without a reading.
pub fn decode_spo2_history(stream: &[u8]) -> Result<Vec<Spo2Record>, Error> {
    Ok(byte_readings(stream)?
        .map(|(at, percent)| Spo2Record { at, percent })
        .collect())
}

/// Stress history (type 18, feature 13); a zero byte is an interval without a reading.
pub fn decode_stress_history(stream: &[u8]) -> Result<Vec<StressRecord>, Error> {
    Ok(byte_readings(stream)?
        .map(|(at, score)| StressRecord { at, score })
        .collect())
}

/// Respiratory-rate history (type 6, feature 3); a zero byte is an interval without a reading.
pub fn decode_respiration_history(stream: &[u8]) -> Result<Vec<RespirationRecord>, Error> {
    Ok(byte_readings(stream)?
        .map(|(at, breaths_per_minute)| RespirationRecord {
            at,
            breaths_per_minute,
        })
        .collect())
}

/// Blood-pressure history (type 5, feature 2): `[systolic][diastolic]`; the vendor app drops a zero value, which
/// the sample step leaves out.
pub fn decode_blood_pressure_history(stream: &[u8]) -> Result<Vec<BloodPressureRecord>, Error> {
    Ok(interval_records(stream, BLOOD_PRESSURE_RECORD_LENGTH)?
        .into_iter()
        .map(|(at, record)| BloodPressureRecord {
            at,
            systolic_mmhg: record[0],
            diastolic_mmhg: record[1],
        })
        .collect())
}

/// Temperature history (type 17, feature 10): `[wrist i16][body i16]` big-endian; the vendor app keeps a record
/// only when its body value is above zero.
pub fn decode_temperature_history(stream: &[u8]) -> Result<Vec<TemperatureRecord>, Error> {
    Ok(interval_records(stream, TEMPERATURE_RECORD_LENGTH)?
        .into_iter()
        .map(|(at, record)| TemperatureRecord {
            at,
            wrist_centi_celsius: i16_at(record, 0),
            body_centi_celsius: i16_at(record, 2),
        })
        .filter(|record| record.body_centi_celsius > 0)
        .collect())
}

fn byte_readings(stream: &[u8]) -> Result<impl Iterator<Item = (RecordTime, u8)>, Error> {
    Ok(interval_records(stream, BYTE_RECORD_LENGTH)?
        .into_iter()
        .map(|(at, record)| (at, record[0]))
        .filter(|(_, value)| *value != NO_READING))
}

/// Step records grow with feature 259 (distance and calories) and then 539 (active minutes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepLayout {
    StepsOnly,
    WithDistanceAndCalories,
    WithActiveMinutes,
}

impl StepLayout {
    pub fn for_device(device: &DeviceInfo) -> Self {
        if !device.supports(Feature::STEP_DISTANCE_AND_CALORIES) {
            return StepLayout::StepsOnly;
        }
        if device.supports(Feature::STEP_ACTIVE_MINUTES) {
            return StepLayout::WithActiveMinutes;
        }
        StepLayout::WithDistanceAndCalories
    }

    fn record_length(self) -> usize {
        match self {
            StepLayout::StepsOnly => STEPS_ONLY_LENGTH,
            StepLayout::WithDistanceAndCalories => WITH_DISTANCE_AND_CALORIES_LENGTH,
            StepLayout::WithActiveMinutes => WITH_ACTIVE_MINUTES_LENGTH,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepRecord {
    pub at: RecordTime,
    pub steps: u16,
    pub distance_centimetres: Option<u16>,
    /// Thousandths of a kilocalorie.
    pub calories: Option<u16>,
    pub active_minutes: Option<u16>,
}

/// Step history (type 1), kept as sent: the vendor app also drops zero counts and counts above an
/// interval-derived bound the facts do not give.
pub fn decode_step_history(stream: &[u8], layout: StepLayout) -> Result<Vec<StepRecord>, Error> {
    Ok(interval_records(stream, layout.record_length())?
        .into_iter()
        .map(|(at, record)| StepRecord {
            at,
            steps: u16_at(record, 0).expect("every step record starts with its count"),
            distance_centimetres: u16_at(record, DISTANCE_OFFSET),
            calories: u16_at(record, CALORIES_OFFSET),
            active_minutes: u16_at(record, ACTIVE_MINUTES_OFFSET),
        })
        .collect())
}

/// A stage sampled over the 5 minutes that end at `ends_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSlot {
    pub ends_at: RecordTime,
    pub stage: SleepStage,
}

/// Sleep history (type 2) without feature 268. The vendor app also trims leading and trailing awake slots,
/// bridges gaps up to 15 minutes and groups nights; that is left to the caller.
pub fn decode_sleep_history(stream: &[u8]) -> Result<Vec<SleepSlot>, Error> {
    Ok(interval_records(stream, BYTE_RECORD_LENGTH)?
        .into_iter()
        .map(|(ends_at, record)| SleepSlot {
            ends_at,
            stage: sleep_stage(record[0]),
        })
        .collect())
}

/// A stage the watch held until `ends_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepChange {
    pub ends_at: RecordTime,
    pub stage: SleepStage,
}

/// When the watch's next sleep day begins: 20:00 with feature 522, otherwise 13:00.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepDayStart {
    Evening,
    Afternoon,
}

impl SleepDayStart {
    pub fn for_device(device: &DeviceInfo) -> Self {
        if device.supports(Feature::EVENING_SLEEP_DAY) {
            SleepDayStart::Evening
        } else {
            SleepDayStart::Afternoon
        }
    }

    fn minute_of_day(self) -> u32 {
        match self {
            SleepDayStart::Evening => EVENING_SLEEP_DAY_START_MINUTE,
            SleepDayStart::Afternoon => AFTERNOON_SLEEP_DAY_START_MINUTE,
        }
    }

    fn sleep_day(self, start: RecordTime) -> LocalDate {
        if start.minutes >= self.minute_of_day() {
            start.date.days_after(1)
        } else {
            start.date
        }
    }
}

/// Sleep history (type 2) with feature 268, one night per sleep day: each block start is an awake mark, then
/// 5-byte `[date u16][minute of day u16][stage]` changes follow; blocks of the same sleep day join.
pub fn decode_timed_sleep_history(
    stream: &[u8],
    day_start: SleepDayStart,
) -> Result<Vec<Vec<SleepChange>>, Error> {
    let mut nights: Vec<(LocalDate, Vec<SleepChange>)> = Vec::new();
    for (header, records) in blocks(stream, TIMED_SLEEP_RECORD_LENGTH)? {
        let opening = SleepChange {
            ends_at: header.start,
            stage: SleepStage::Awake,
        };
        let (changes, _) = records.as_chunks::<TIMED_SLEEP_RECORD_LENGTH>();
        let marks = std::iter::once(opening).chain(changes.iter().map(timed_sleep_change));
        let sleep_day = day_start.sleep_day(header.start);
        match nights.iter_mut().find(|(day, _)| *day == sleep_day) {
            Some((_, night)) => night.extend(marks),
            None => nights.push((sleep_day, marks.collect())),
        }
    }
    Ok(nights.into_iter().map(|(_, night)| night).collect())
}

fn timed_sleep_change(record: &[u8; TIMED_SLEEP_RECORD_LENGTH]) -> SleepChange {
    let [date_high, date_low, minute_high, minute_low, stage] = *record;
    SleepChange {
        ends_at: record_time([date_high, date_low], [minute_high, minute_low]),
        stage: timed_sleep_stage(stage),
    }
}

/// 1 deep, 2 light, 3 awake and, with feature 523, 4 REM.
fn sleep_stage(code: u8) -> SleepStage {
    match code {
        1 => SleepStage::Deep,
        2 => SleepStage::Light,
        3 => SleepStage::Awake,
        4 => SleepStage::Rem,
        other => SleepStage::Unknown(other),
    }
}

/// The timed format also sends 0 for awake.
fn timed_sleep_stage(code: u8) -> SleepStage {
    match code {
        TIMED_AWAKE => SleepStage::Awake,
        other => sleep_stage(other),
    }
}

/// A reading timed to the second: bpm for heart rate (types 131 and 254), percent for SpO2 (type 132).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeasuredValue {
    pub at: LocalDateTime,
    pub value: u8,
}

/// Measured-value history (types 131 and 132, feature 22): blocks of 5-byte `[packed time][value]` records;
/// a zero value is no reading.
pub fn decode_measured_history(stream: &[u8]) -> Result<Vec<MeasuredValue>, Error> {
    Ok(blocks(stream, MEASURED_RECORD_LENGTH)?
        .into_iter()
        .flat_map(|(_, records)| records.as_chunks::<MEASURED_RECORD_LENGTH>().0)
        .map(measured_value)
        .filter(|measured| measured.value != NO_READING)
        .collect())
}

pub(super) fn measured_value(record: &[u8; MEASURED_RECORD_LENGTH]) -> MeasuredValue {
    let [time @ .., value] = *record;
    MeasuredValue {
        at: unpack_time(u32::from_be_bytes(time)),
        value,
    }
}

/// A measured blood pressure, timed to the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeasuredBloodPressure {
    pub at: LocalDateTime,
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
}

/// The measured record has one more byte on watches with feature 21; the facts do not name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeasuredBloodPressureLayout {
    Plain,
    WithExtraByte,
}

impl MeasuredBloodPressureLayout {
    pub fn for_device(device: &DeviceInfo) -> Self {
        if device.supports(Feature::BLOOD_PRESSURE_EXTRA_BYTE) {
            MeasuredBloodPressureLayout::WithExtraByte
        } else {
            MeasuredBloodPressureLayout::Plain
        }
    }

    fn record_length(self) -> usize {
        match self {
            MeasuredBloodPressureLayout::Plain => MEASURED_BLOOD_PRESSURE_LENGTH,
            MeasuredBloodPressureLayout::WithExtraByte => {
                MEASURED_BLOOD_PRESSURE_WITH_EXTRA_BYTE_LENGTH
            }
        }
    }
}

/// Measured blood-pressure history (type 133, feature 22): `[packed time][systolic][diastolic]`.
pub fn decode_measured_blood_pressure_history(
    stream: &[u8],
    layout: MeasuredBloodPressureLayout,
) -> Result<Vec<MeasuredBloodPressure>, Error> {
    Ok(blocks(stream, layout.record_length())?
        .into_iter()
        .flat_map(|(_, records)| records.chunks_exact(layout.record_length()))
        .map(|record| MeasuredBloodPressure {
            at: unpack_time(packed_time_at(record)),
            systolic_mmhg: record[PACKED_TIME_LENGTH],
            diastolic_mmhg: record[PACKED_TIME_LENGTH + 1],
        })
        .collect())
}

/// A measured temperature, timed to the second, in hundredths of a degree Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeasuredTemperature {
    pub at: LocalDateTime,
    pub wrist_centi_celsius: i16,
    pub body_centi_celsius: i16,
}

/// Measured temperature history (type 145, feature 22): `[packed time][wrist i16][body i16]`; the vendor app keeps a
/// record only when its body value is above zero.
pub fn decode_measured_temperature_history(
    stream: &[u8],
) -> Result<Vec<MeasuredTemperature>, Error> {
    Ok(blocks(stream, MEASURED_TEMPERATURE_LENGTH)?
        .into_iter()
        .flat_map(|(_, records)| records.as_chunks::<MEASURED_TEMPERATURE_LENGTH>().0)
        .map(|record| MeasuredTemperature {
            at: unpack_time(packed_time_at(record)),
            wrist_centi_celsius: i16_at(record, PACKED_TIME_LENGTH),
            body_centi_celsius: i16_at(record, PACKED_TIME_LENGTH + 2),
        })
        .filter(|record| record.body_centi_celsius > 0)
        .collect())
}

fn packed_time_at(record: &[u8]) -> u32 {
    let time = record
        .first_chunk::<PACKED_TIME_LENGTH>()
        .expect("every measured record starts with its packed time");
    u32::from_be_bytes(*time)
}

fn i16_at(record: &[u8], offset: usize) -> i16 {
    i16::from_be_bytes([record[offset], record[offset + 1]])
}

/// One stored ECG: a single channel of u16 samples, the first at `start` and one every `sample_interval_ms`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcgRecord {
    pub start: RecordTime,
    pub sample_interval_ms: u16,
    /// Raw, with no scale in the facts; the vendor SDK drops zeros, which may mark missing samples.
    pub samples: Vec<u16>,
}

impl EcgRecord {
    /// Whole hertz as the vendor SDK works it out: 1000 / interval, or 100 when the interval is 0.
    pub fn sample_rate_hz(&self) -> u16 {
        MILLISECONDS_PER_SECOND
            .checked_div(self.sample_interval_ms)
            .unwrap_or(UNSET_INTERVAL_SAMPLE_RATE_HZ)
    }
}

/// ECG history (type 7): every block is one recording; an empty block is none.
pub fn decode_ecg_history(stream: &[u8]) -> Result<Vec<EcgRecord>, Error> {
    Ok(blocks(stream, ECG_SAMPLE_LENGTH)?
        .into_iter()
        .filter(|(_, samples)| !samples.is_empty())
        .map(|(header, samples)| EcgRecord {
            start: header.start,
            sample_interval_ms: header.interval,
            samples: samples
                .as_chunks::<ECG_SAMPLE_LENGTH>()
                .0
                .iter()
                .map(|bytes| u16::from_be_bytes(*bytes))
                .collect(),
        })
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BlockHeader {
    count: u16,
    start: RecordTime,
    /// Minutes between records; milliseconds per sample in an ECG block.
    interval: u16,
}

impl BlockHeader {
    /// Record `index` falls `index` intervals after the block start.
    fn record_times(self) -> impl Iterator<Item = RecordTime> {
        (0..u32::from(self.count)).map(move |index| RecordTime {
            date: self.start.date,
            minutes: self.start.minutes + index * u32::from(self.interval),
        })
    }
}

/// Every record of a stream with the time its block gives it.
fn interval_records(
    stream: &[u8],
    record_length: usize,
) -> Result<Vec<(RecordTime, &[u8])>, Error> {
    Ok(blocks(stream, record_length)?
        .into_iter()
        .flat_map(|(header, records)| {
            header
                .record_times()
                .zip(records.chunks_exact(record_length))
        })
        .collect())
}

/// `[count u16][date u16][start minute of day u16][interval minutes u16]`, then `count` records, repeated.
fn blocks(stream: &[u8], record_length: usize) -> Result<Vec<(BlockHeader, &[u8])>, Error> {
    let mut blocks = Vec::new();
    let mut rest = stream;
    while !rest.is_empty() {
        let (header, after_header) = block_header(rest)?;
        let length = usize::from(header.count) * record_length;
        if after_header.len() < length {
            return Err(Error::ValueTooShort {
                length: after_header.len(),
                minimum: length,
            });
        }
        let (records, after_block) = after_header.split_at(length);
        blocks.push((header, records));
        rest = after_block;
    }
    Ok(blocks)
}

fn block_header(bytes: &[u8]) -> Result<(BlockHeader, &[u8]), Error> {
    let Some((header, rest)) = bytes.split_first_chunk::<BLOCK_HEADER_LENGTH>() else {
        return Err(Error::ValueTooShort {
            length: bytes.len(),
            minimum: BLOCK_HEADER_LENGTH,
        });
    };
    let [
        count_high,
        count_low,
        date_high,
        date_low,
        minute_high,
        minute_low,
        interval_high,
        interval_low,
    ] = *header;
    let header = BlockHeader {
        count: u16::from_be_bytes([count_high, count_low]),
        start: record_time([date_high, date_low], [minute_high, minute_low]),
        interval: u16::from_be_bytes([interval_high, interval_low]),
    };
    Ok((header, rest))
}

/// `[date u16][minute of day u16]`, as block headers and timed sleep records carry it.
fn record_time(date: [u8; 2], minute_of_day: [u8; 2]) -> RecordTime {
    RecordTime {
        date: unpack_date(u16::from_be_bytes(date)),
        minutes: u32::from(u16::from_be_bytes(minute_of_day)),
    }
}

fn u16_at(record: &[u8], offset: usize) -> Option<u16> {
    record
        .get(offset..)
        .and_then(<[u8]>::first_chunk)
        .map(|bytes| u16::from_be_bytes(*bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::LocalDate;

    const NOVEMBER_28_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 28,
    };
    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn at(date: LocalDate, minutes: u32) -> RecordTime {
        RecordTime { date, minutes }
    }

    #[test]
    fn times_records_by_block_start_and_interval_and_skips_empty_blocks_and_zeros() {
        let stream = hex("0003357c0564001e4800410000357c000000050001357d0000000550");

        assert_eq!(
            decode_heart_rate_history(&stream),
            Ok(vec![
                HeartRateRecord {
                    at: at(NOVEMBER_28_2026, 1_380),
                    bpm: 72
                },
                HeartRateRecord {
                    at: at(NOVEMBER_28_2026, 1_440),
                    bpm: 65
                },
                HeartRateRecord {
                    at: at(NOVEMBER_29_2026, 0),
                    bpm: 80
                },
            ])
        );
    }

    #[test]
    fn reads_spo2_history_as_percentages() {
        assert_eq!(
            decode_spo2_history(&hex("0001357d0000000562")),
            Ok(vec![Spo2Record {
                at: at(NOVEMBER_29_2026, 0),
                percent: 98
            }])
        );
    }

    #[test]
    fn reads_stress_history_as_scores_and_drops_a_zero() {
        assert_eq!(
            decode_stress_history(&hex("0004357d01e0000f23002465")),
            Ok(vec![
                StressRecord {
                    at: at(NOVEMBER_29_2026, 480),
                    score: 35
                },
                StressRecord {
                    at: at(NOVEMBER_29_2026, 510),
                    score: 36
                },
                StressRecord {
                    at: at(NOVEMBER_29_2026, 525),
                    score: 101
                },
            ])
        );
    }

    #[test]
    fn reads_respiration_history_as_breaths_per_minute() {
        assert_eq!(
            decode_respiration_history(&hex("0002357d01e00005100f")),
            Ok(vec![
                RespirationRecord {
                    at: at(NOVEMBER_29_2026, 480),
                    breaths_per_minute: 16
                },
                RespirationRecord {
                    at: at(NOVEMBER_29_2026, 485),
                    breaths_per_minute: 15
                },
            ])
        );
    }

    #[test]
    fn rejects_a_stream_cut_inside_a_block_header() {
        assert_eq!(
            decode_heart_rate_history(&[0x00, 0x01, 0x35]),
            Err(Error::ValueTooShort {
                length: 3,
                minimum: 8
            })
        );
    }

    fn ecg_record(sample_interval_ms: u16) -> EcgRecord {
        EcgRecord {
            start: at(NOVEMBER_29_2026, 510),
            sample_interval_ms,
            samples: vec![2_048, 0, 65_535],
        }
    }

    #[test]
    fn reads_each_ecg_block_as_one_recording_of_big_endian_samples() {
        assert_eq!(
            decode_ecg_history(&hex("0003357d01fe000408000000ffff")),
            Ok(vec![ecg_record(4)])
        );
    }

    #[test]
    fn skips_an_empty_ecg_block() {
        assert_eq!(decode_ecg_history(&hex("0000357d01fe0004")), Ok(Vec::new()));
    }

    #[test]
    fn rates_an_ecg_by_its_milliseconds_per_sample() {
        assert_eq!(ecg_record(4).sample_rate_hz(), 250);
    }

    #[test]
    fn rates_an_ecg_without_an_interval_at_100_hz() {
        assert_eq!(ecg_record(0).sample_rate_hz(), 100);
    }

    #[test]
    fn rejects_a_block_with_fewer_records_than_its_count() {
        assert_eq!(
            decode_heart_rate_history(&hex("0003357c0564001e4800")),
            Err(Error::ValueTooShort {
                length: 2,
                minimum: 3
            })
        );
    }

    #[test]
    fn reads_every_field_of_an_eight_byte_step_record() {
        assert_eq!(
            decode_step_history(
                &hex("0001357d01e0000f04d2d431b26e000c"),
                StepLayout::WithActiveMinutes
            ),
            Ok(vec![StepRecord {
                at: at(NOVEMBER_29_2026, 480),
                steps: 1_234,
                distance_centimetres: Some(54_321),
                calories: Some(45_678),
                active_minutes: Some(12),
            }])
        );
    }

    #[test]
    fn reads_two_byte_step_records_without_the_optional_fields() {
        let records = decode_step_history(&hex("0002357d01e0000f04d20000"), StepLayout::StepsOnly);

        assert_eq!(
            records.map(|records| records[1]),
            Ok(StepRecord {
                at: at(NOVEMBER_29_2026, 495),
                steps: 0,
                distance_centimetres: None,
                calories: None,
                active_minutes: None,
            })
        );
    }

    #[test]
    fn sizes_step_records_by_features_259_and_539() {
        let distance = Feature::STEP_DISTANCE_AND_CALORIES;
        let active = Feature::STEP_ACTIVE_MINUTES;
        let devices = [
            DeviceInfo::with_features(&[]),
            DeviceInfo::with_features(&[active]),
            DeviceInfo::with_features(&[distance]),
            DeviceInfo::with_features(&[distance, active]),
        ];

        assert_eq!(
            devices.each_ref().map(StepLayout::for_device),
            [
                StepLayout::StepsOnly,
                StepLayout::StepsOnly,
                StepLayout::WithDistanceAndCalories,
                StepLayout::WithActiveMinutes
            ]
        );
    }

    #[test]
    fn maps_sleep_codes_and_times_each_slot_by_its_end() {
        assert_eq!(
            decode_sleep_history(&hex("0004357c0582000503020104")),
            Ok(vec![
                SleepSlot {
                    ends_at: at(NOVEMBER_28_2026, 1_410),
                    stage: SleepStage::Awake
                },
                SleepSlot {
                    ends_at: at(NOVEMBER_28_2026, 1_415),
                    stage: SleepStage::Light
                },
                SleepSlot {
                    ends_at: at(NOVEMBER_28_2026, 1_420),
                    stage: SleepStage::Deep
                },
                SleepSlot {
                    ends_at: at(NOVEMBER_28_2026, 1_425),
                    stage: SleepStage::Rem
                },
            ])
        );
    }

    #[test]
    fn keeps_an_undocumented_sleep_code() {
        assert_eq!(sleep_stage(0), SleepStage::Unknown(0));
    }

    #[test]
    fn opens_each_timed_sleep_block_awake_and_reads_0_as_awake() {
        assert_eq!(
            decode_timed_sleep_history(
                &hex("0002357c05780000357c058c02357d001e00"),
                SleepDayStart::Afternoon
            ),
            Ok(vec![vec![
                SleepChange {
                    ends_at: at(NOVEMBER_28_2026, 1_400),
                    stage: SleepStage::Awake
                },
                SleepChange {
                    ends_at: at(NOVEMBER_28_2026, 1_420),
                    stage: SleepStage::Light
                },
                SleepChange {
                    ends_at: at(NOVEMBER_29_2026, 30),
                    stage: SleepStage::Awake
                },
            ]])
        );
    }

    #[test]
    fn joins_timed_sleep_blocks_of_the_same_sleep_day() {
        // Blocks starting 28 Nov 23:20 and the next day at 00:30 or 01:00.
        let night = decode_timed_sleep_history(
            &hex("0000357c057800000000357d001e0000"),
            SleepDayStart::Afternoon,
        );

        assert_eq!(night.map(|nights| nights.len()), Ok(1));
    }

    #[test]
    fn starts_the_next_sleep_day_at_13_00() {
        // Blocks starting 28 Nov 13:00 and the next day at 00:30 or 01:00.
        let nights = decode_timed_sleep_history(
            &hex("0000357c030c00000000357d003c0000"),
            SleepDayStart::Afternoon,
        );

        assert_eq!(nights.map(|nights| nights.len()), Ok(1));
    }

    #[test]
    fn keeps_19_00_on_the_same_sleep_day_with_feature_522() {
        // Blocks starting 28 Nov 19:00 and the next day at 00:30 or 01:00.
        let nights = decode_timed_sleep_history(
            &hex("0000357c047400000000357d003c0000"),
            SleepDayStart::Evening,
        );

        assert_eq!(nights.map(|nights| nights.len()), Ok(2));
    }

    #[test]
    fn reads_measured_values_with_their_own_time() {
        assert_eq!(
            decode_measured_history(&hex("0001357d01fe00006afa878f48")),
            Ok(vec![MeasuredValue {
                at: LocalDateTime {
                    year: 2026,
                    month: 11,
                    day: 29,
                    hour: 8,
                    minute: 30,
                    second: 15
                },
                value: 72
            }])
        );
    }

    #[test]
    fn drops_a_measured_value_of_zero() {
        assert_eq!(
            decode_measured_history(&hex("0001357d01fe00006afa878f00")),
            Ok(vec![])
        );
    }

    #[test]
    fn reads_blood_pressure_history_as_systolic_then_diastolic() {
        assert_eq!(
            decode_blood_pressure_history(&hex("0002357d01e0000f78500000")),
            Ok(vec![
                BloodPressureRecord {
                    at: at(NOVEMBER_29_2026, 480),
                    systolic_mmhg: 120,
                    diastolic_mmhg: 80
                },
                BloodPressureRecord {
                    at: at(NOVEMBER_29_2026, 495),
                    systolic_mmhg: 0,
                    diastolic_mmhg: 0
                },
            ])
        );
    }

    #[test]
    fn reads_temperature_history_in_hundredths_of_a_degree() {
        assert_eq!(
            decode_temperature_history(&hex("0001357d01e0000f0d540e4c")),
            Ok(vec![TemperatureRecord {
                at: at(NOVEMBER_29_2026, 480),
                wrist_centi_celsius: 3_412,
                body_centi_celsius: 3_660
            }])
        );
    }

    #[test]
    fn drops_a_temperature_record_whose_body_value_is_zero() {
        assert_eq!(
            decode_temperature_history(&hex("0001357d01e0000f0d7f0000")),
            Ok(vec![])
        );
    }

    const NOVEMBER_29_2026_08_30_15: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 8,
        minute: 30,
        second: 15,
    };

    #[test]
    fn reads_a_measured_blood_pressure_with_its_own_time() {
        assert_eq!(
            decode_measured_blood_pressure_history(
                &hex("0001357d000000016afa878f7850"),
                MeasuredBloodPressureLayout::Plain
            ),
            Ok(vec![MeasuredBloodPressure {
                at: NOVEMBER_29_2026_08_30_15,
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            }])
        );
    }

    #[test]
    fn steps_over_the_extra_byte_of_a_seven_byte_measured_blood_pressure() {
        assert_eq!(
            decode_measured_blood_pressure_history(
                &hex("0002357d000000016afa878f78500a6afa878f76480b"),
                MeasuredBloodPressureLayout::WithExtraByte
            )
            .map(|records| records[1].systolic_mmhg),
            Ok(118)
        );
    }

    #[test]
    fn picks_the_seven_byte_layout_with_feature_21() {
        assert_eq!(
            MeasuredBloodPressureLayout::for_device(&DeviceInfo::with_features(&[
                Feature::BLOOD_PRESSURE_EXTRA_BYTE
            ])),
            MeasuredBloodPressureLayout::WithExtraByte
        );
    }

    #[test]
    fn picks_the_six_byte_layout_without_feature_21() {
        assert_eq!(
            MeasuredBloodPressureLayout::for_device(&DeviceInfo::with_features(&[])),
            MeasuredBloodPressureLayout::Plain
        );
    }

    #[test]
    fn reads_a_measured_temperature_with_its_own_time() {
        assert_eq!(
            decode_measured_temperature_history(&hex("0001357d000000016afa878f0d540e4c")),
            Ok(vec![MeasuredTemperature {
                at: NOVEMBER_29_2026_08_30_15,
                wrist_centi_celsius: 3_412,
                body_centi_celsius: 3_660
            }])
        );
    }

    #[test]
    fn drops_a_measured_temperature_whose_body_value_is_zero() {
        assert_eq!(
            decode_measured_temperature_history(&hex("0001357d000000016afa878f0d7f0000")),
            Ok(vec![])
        );
    }
}
