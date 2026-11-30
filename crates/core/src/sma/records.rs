use super::{Error, KeyFlag, request_frame};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, divide_rounding_half_up, joules_from_kilocalorie_parts,
};
use crate::time::{UnixSeconds, UtcOffset};

const DATA_COMMAND: u8 = 0x05;
const SECONDS_FROM_1970_TO_2000: i64 = 946_684_800;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_DAY: u32 = 86_400;
const HEART_RATE_RECORD_LENGTH: usize = 6;
const BLOOD_PRESSURE_RECORD_LENGTH: usize = 6;
const TEMPERATURE_RECORD_LENGTH: usize = 6;
const BLOOD_OXYGEN_RECORD_LENGTH: usize = 6;
const STRESS_RECORD_LENGTH: usize = 6;
const HEART_RATE_VARIABILITY_RECORD_LENGTH: usize = 6;
const HIGHEST_STRESS: u8 = 100;
const NO_HEART_RATE_VARIABILITY: u8 = 0;
const ACTIVITY_RECORD_LENGTH: usize = 16;
const TEN_THOUSANDTHS_PER_UNIT: u32 = 10_000;
const SLEEP_RECORD_LENGTH: usize = 7;

/// A stored history the watch keeps until the phone deletes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum History {
    Activity = 0x02,
    HeartRate = 0x03,
    BloodPressure = 0x04,
    Sleep = 0x05,
    Temperature = 0x08,
    BloodOxygen = 0x09,
    /// The watch calls its stress readings PRESSURE.
    Stress = 0x0D,
    HeartRateVariability = 0x0A,
}

impl History {
    /// The 05xx key the watch lists in its device info when it keeps this history.
    pub fn data_key(self) -> u16 {
        u16::from_be_bytes([DATA_COMMAND, self as u8])
    }
}

pub fn history_read_request(history: History) -> Vec<u8> {
    request_frame(DATA_COMMAND, history as u8, KeyFlag::Read, &[])
        .expect("an empty payload always fits a frame")
}

/// Sent after every non-empty batch so the watch releases those records.
pub fn history_delete_request(history: History) -> Vec<u8> {
    request_frame(DATA_COMMAND, history as u8, KeyFlag::Delete, &[])
        .expect("an empty payload always fits a frame")
}

/// Seconds since 2000-01-01T00:00:00 in the watch's local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeviceTime(pub u32);

impl DeviceTime {
    pub fn instant(&self, offset: UtcOffset) -> Option<UnixSeconds> {
        let local = i64::from(self.0) + SECONDS_FROM_1970_TO_2000;
        let utc = local - i64::from(offset.minutes) * SECONDS_PER_MINUTE;
        u32::try_from(utc).ok().map(UnixSeconds)
    }

    /// The local midnight that starts this time's day.
    pub fn midnight(&self) -> DeviceTime {
        DeviceTime(self.0 - self.0 % SECONDS_PER_DAY)
    }

    fn checked_instant(&self, offset: UtcOffset) -> Result<UnixSeconds, InstantOutOfRange> {
        self.instant(offset).ok_or(InstantOutOfRange)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateRecord {
    pub at: DeviceTime,
    pub bpm: u8,
}

impl HeartRateRecord {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        reading_at(self.at, offset, Measurement::HeartRate { bpm: self.bpm })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BloodPressureRecord {
    pub at: DeviceTime,
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
}

impl BloodPressureRecord {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        let measurement = Measurement::BloodPressure {
            systolic_mmhg: u16::from(self.systolic_mmhg),
            diastolic_mmhg: u16::from(self.diastolic_mmhg),
        };
        reading_at(self.at, offset, measurement)
    }
}

/// The watch's wrist-measured body temperature in tenths of a degree Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemperatureRecord {
    pub at: DeviceTime,
    pub deci_celsius: i16,
}

impl TemperatureRecord {
    /// A temperature below zero is no reading a wrist gives, so it has no sample.
    pub fn sample(&self, offset: UtcOffset) -> Result<Option<Sample>, InstantOutOfRange> {
        u16::try_from(self.deci_celsius)
            .ok()
            .map(|deci_celsius| {
                reading_at(
                    self.at,
                    offset,
                    Measurement::SkinTemperature { deci_celsius },
                )
            })
            .transpose()
    }
}

/// The vendor reads the saturation as a signed byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BloodOxygenRecord {
    pub at: DeviceTime,
    pub percent: i8,
}

impl BloodOxygenRecord {
    /// A negative saturation is no reading, so it has no sample.
    pub fn sample(&self, offset: UtcOffset) -> Result<Option<Sample>, InstantOutOfRange> {
        u8::try_from(self.percent)
            .ok()
            .map(|percent| reading_at(self.at, offset, Measurement::OxygenSaturation { percent }))
            .transpose()
    }
}

/// A stress reading on the 0-100 scale the facts give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressRecord {
    pub at: DeviceTime,
    pub score: u8,
}

impl StressRecord {
    /// A score above 100 is outside the stated scale, so it has no sample.
    pub fn sample(&self, offset: UtcOffset) -> Result<Option<Sample>, InstantOutOfRange> {
        (self.score <= HIGHEST_STRESS)
            .then(|| {
                let score = self.score;
                reading_at(self.at, offset, Measurement::Stress { score })
            })
            .transpose()
    }
}

/// A heart rate variability reading, the raw byte being milliseconds; the watch does not name the method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartRateVariabilityRecord {
    pub at: DeviceTime,
    pub milliseconds: u8,
}

impl HeartRateVariabilityRecord {
    /// A value of 0 means no reading, so it has no sample.
    pub fn sample(&self, offset: UtcOffset) -> Result<Option<Sample>, InstantOutOfRange> {
        (self.milliseconds != NO_HEART_RATE_VARIABILITY)
            .then(|| {
                let milliseconds = u16::from(self.milliseconds);
                reading_at(
                    self.at,
                    offset,
                    Measurement::HeartRateVariability { milliseconds },
                )
            })
            .transpose()
    }
}

/// The running calories and distance of the day, in ten-thousandths of a kcal and of a meter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyTotals {
    pub calories: i32,
    pub distance: i32,
}

impl DailyTotals {
    const AT_MIDNIGHT: DailyTotals = DailyTotals {
        calories: 0,
        distance: 0,
    };

    fn since(&self, baseline: DailyTotals) -> Vec<Measurement> {
        let calories =
            increase(self.calories, baseline.calories).map(|calories| Measurement::ActiveEnergy {
                joules: joules_from_kilocalorie_parts(calories, TEN_THOUSANDTHS_PER_UNIT),
            });
        let distance =
            increase(self.distance, baseline.distance).map(|distance| Measurement::Distance {
                meters: divide_rounding_half_up(distance, TEN_THOUSANDTHS_PER_UNIT),
            });
        [distance, calories].into_iter().flatten().collect()
    }
}

/// A negative total is no total, and a total that fell has no increase.
fn increase(total: i32, baseline: i32) -> Option<u32> {
    u32::try_from(total)
        .ok()?
        .checked_sub(u32::try_from(baseline).ok()?)
}

/// Steps, calories and distance are the running totals for the day at `at`; consecutive records give what
/// came in between. A state saved before the calories and distance were read has no totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityRecord {
    pub at: DeviceTime,
    pub daily_steps: u32,
    pub daily_totals: Option<DailyTotals>,
}

impl ActivityRecord {
    /// Steps since the previous record of the same day, or since midnight when there is none.
    ///
    /// A record earlier than that one, or with a smaller total, gives no sample.
    pub fn steps_since(
        &self,
        previous: Option<ActivityRecord>,
        offset: UtcOffset,
    ) -> Result<Option<Sample>, InstantOutOfRange> {
        let baseline = self.baseline(previous);
        let steps = self.daily_steps.checked_sub(baseline.daily_steps);
        match steps {
            Some(steps) => self.sample_since(baseline, Measurement::StepCount(steps), offset),
            None => Ok(None),
        }
    }

    /// Distance and active energy since the previous record of the same day, on the interval of its steps.
    ///
    /// A total that fell, or that the previous record never had, gives no sample.
    pub fn totals_since(
        &self,
        previous: Option<ActivityRecord>,
        offset: UtcOffset,
    ) -> Result<Vec<Sample>, InstantOutOfRange> {
        let baseline = self.baseline(previous);
        let Some((totals, baseline_totals)) = self.daily_totals.zip(baseline.daily_totals) else {
            return Ok(Vec::new());
        };
        totals
            .since(baseline_totals)
            .into_iter()
            .filter_map(|measurement| self.sample_since(baseline, measurement, offset).transpose())
            .collect()
    }

    fn baseline(&self, previous: Option<ActivityRecord>) -> ActivityRecord {
        previous
            .filter(|previous| previous.at.midnight() == self.at.midnight())
            .unwrap_or(self.day_start())
    }

    fn sample_since(
        &self,
        baseline: ActivityRecord,
        measurement: Measurement,
        offset: UtcOffset,
    ) -> Result<Option<Sample>, InstantOutOfRange> {
        if baseline.at > self.at {
            return Ok(None);
        }
        Ok(Some(Sample {
            start: baseline.at.checked_instant(offset)?,
            end: self.at.checked_instant(offset)?,
            measurement,
        }))
    }

    fn day_start(&self) -> ActivityRecord {
        ActivityRecord {
            at: self.at.midnight(),
            daily_steps: 0,
            daily_totals: Some(DailyTotals::AT_MIDNIGHT),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepMode {
    Deep,
    Light,
    Awake,
    Nap,
    Rem,
    Start,
    End,
    Other(u8),
}

impl From<u8> for SleepMode {
    fn from(code: u8) -> Self {
        match code {
            1 => SleepMode::Deep,
            2 => SleepMode::Light,
            3 => SleepMode::Awake,
            8 => SleepMode::Nap,
            9 => SleepMode::Rem,
            17 => SleepMode::Start,
            34 => SleepMode::End,
            other => SleepMode::Other(other),
        }
    }
}

/// A mode that starts at `at` and lasts until the next point, with the light and strong movements counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepPoint {
    pub at: DeviceTime,
    pub mode: SleepMode,
    pub soft: u8,
    pub strong: u8,
}

pub fn decode_heart_rate_records(payload: &[u8]) -> Result<Vec<HeartRateRecord>, Error> {
    fixed_records::<HEART_RATE_RECORD_LENGTH, _>(payload, |record| HeartRateRecord {
        at: device_time(record),
        bpm: record[4],
    })
}

pub fn decode_blood_pressure_records(payload: &[u8]) -> Result<Vec<BloodPressureRecord>, Error> {
    fixed_records::<BLOOD_PRESSURE_RECORD_LENGTH, _>(payload, |record| BloodPressureRecord {
        at: device_time(record),
        systolic_mmhg: record[4],
        diastolic_mmhg: record[5],
    })
}

pub fn decode_temperature_records(payload: &[u8]) -> Result<Vec<TemperatureRecord>, Error> {
    fixed_records::<TEMPERATURE_RECORD_LENGTH, _>(payload, |record| TemperatureRecord {
        at: device_time(record),
        deci_celsius: i16::from_be_bytes([record[4], record[5]]),
    })
}

pub fn decode_blood_oxygen_records(payload: &[u8]) -> Result<Vec<BloodOxygenRecord>, Error> {
    fixed_records::<BLOOD_OXYGEN_RECORD_LENGTH, _>(payload, |record| BloodOxygenRecord {
        at: device_time(record),
        percent: i8::from_be_bytes([record[4]]),
    })
}

pub fn decode_stress_records(payload: &[u8]) -> Result<Vec<StressRecord>, Error> {
    fixed_records::<STRESS_RECORD_LENGTH, _>(payload, |record| StressRecord {
        at: device_time(record),
        score: record[4],
    })
}

pub fn decode_heart_rate_variability_records(
    payload: &[u8],
) -> Result<Vec<HeartRateVariabilityRecord>, Error> {
    fixed_records::<HEART_RATE_VARIABILITY_RECORD_LENGTH, _>(payload, |record| {
        HeartRateVariabilityRecord {
            at: device_time(record),
            milliseconds: record[4],
        }
    })
}

pub fn decode_activity_records(payload: &[u8]) -> Result<Vec<ActivityRecord>, Error> {
    fixed_records::<ACTIVITY_RECORD_LENGTH, _>(payload, |record| ActivityRecord {
        at: device_time(record),
        daily_steps: u32::from_be_bytes([0, record[5], record[6], record[7]]),
        daily_totals: Some(DailyTotals {
            calories: i32::from_be_bytes([record[8], record[9], record[10], record[11]]),
            distance: i32::from_be_bytes([record[12], record[13], record[14], record[15]]),
        }),
    })
}

pub fn decode_sleep_points(payload: &[u8]) -> Result<Vec<SleepPoint>, Error> {
    fixed_records::<SLEEP_RECORD_LENGTH, _>(payload, |record| SleepPoint {
        at: device_time(record),
        mode: SleepMode::from(record[4]),
        soft: record[5],
        strong: record[6],
    })
}

fn fixed_records<const LENGTH: usize, T>(
    payload: &[u8],
    decode: impl Fn(&[u8; LENGTH]) -> T,
) -> Result<Vec<T>, Error> {
    if !payload.len().is_multiple_of(LENGTH) {
        return Err(Error::InvalidRecordLength {
            length: payload.len(),
            record_length: LENGTH,
        });
    }
    let (records, _) = payload.as_chunks::<LENGTH>();
    Ok(records.iter().map(decode).collect())
}

fn reading_at(
    at: DeviceTime,
    offset: UtcOffset,
    measurement: Measurement,
) -> Result<Sample, InstantOutOfRange> {
    let instant = at.checked_instant(offset)?;
    Ok(Sample {
        start: instant,
        end: instant,
        measurement,
    })
}

fn device_time(record: &[u8]) -> DeviceTime {
    DeviceTime(u32::from_be_bytes([
        record[0], record[1], record[2], record[3],
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOVEMBER_29_2026_08_00_LOCAL: DeviceTime = DeviceTime(849_254_400);
    const NOVEMBER_29_2026_07_00_LOCAL: DeviceTime = DeviceTime(849_250_800);
    const NOVEMBER_28_2026_23_00_LOCAL: DeviceTime = DeviceTime(849_222_000);
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const MIDNIGHT_INSTANT: UnixSeconds = UnixSeconds(1_795_890_600);
    const SEVEN_AM_INSTANT: UnixSeconds = UnixSeconds(1_795_915_800);
    const EIGHT_AM_INSTANT: UnixSeconds = UnixSeconds(1_795_919_400);
    const EVERY_HISTORY: [History; 8] = [
        History::Activity,
        History::HeartRate,
        History::BloodPressure,
        History::Sleep,
        History::Temperature,
        History::BloodOxygen,
        History::Stress,
        History::HeartRateVariability,
    ];

    fn steps(at: DeviceTime, daily_steps: u32) -> ActivityRecord {
        ActivityRecord {
            at,
            daily_steps,
            daily_totals: None,
        }
    }

    fn with_totals(at: DeviceTime, calories: i32, distance: i32) -> ActivityRecord {
        ActivityRecord {
            daily_totals: Some(DailyTotals { calories, distance }),
            ..steps(at, 0)
        }
    }

    fn step_sample(start: UnixSeconds, steps: u32) -> Option<Sample> {
        Some(Sample {
            start,
            end: EIGHT_AM_INSTANT,
            measurement: Measurement::StepCount(steps),
        })
    }

    fn reading(measurement: Measurement) -> Sample {
        Sample {
            start: EIGHT_AM_INSTANT,
            end: EIGHT_AM_INSTANT,
            measurement,
        }
    }

    #[test]
    fn builds_the_documented_history_reads() {
        let reads: Vec<_> = EVERY_HISTORY.map(history_read_request).into();

        assert_eq!(
            reads,
            vec![
                vec![0xAB, 0x01, 0x00, 0x03, 0xAD, 0x10, 0x05, 0x02, 0x10],
                vec![0xAB, 0x01, 0x00, 0x03, 0x3D, 0x11, 0x05, 0x03, 0x10],
                vec![0xAB, 0x01, 0x00, 0x03, 0x0D, 0x13, 0x05, 0x04, 0x10],
                vec![0xAB, 0x01, 0x00, 0x03, 0x9D, 0x12, 0x05, 0x05, 0x10],
                vec![0xAB, 0x01, 0x00, 0x03, 0x0D, 0x16, 0x05, 0x08, 0x10],
                vec![0xAB, 0x01, 0x00, 0x03, 0x9D, 0x17, 0x05, 0x09, 0x10],
                vec![0xAB, 0x01, 0x00, 0x03, 0x5D, 0x15, 0x05, 0x0D, 0x10],
                vec![0xAB, 0x01, 0x00, 0x03, 0x6D, 0x17, 0x05, 0x0A, 0x10],
            ]
        );
    }

    #[test]
    fn builds_the_documented_history_deletes() {
        let deletes: Vec<_> = EVERY_HISTORY.map(history_delete_request).into();

        assert_eq!(
            deletes,
            vec![
                vec![0xAB, 0x01, 0x00, 0x03, 0x75, 0x11, 0x05, 0x02, 0x30],
                vec![0xAB, 0x01, 0x00, 0x03, 0xE5, 0x10, 0x05, 0x03, 0x30],
                vec![0xAB, 0x01, 0x00, 0x03, 0xD5, 0x12, 0x05, 0x04, 0x30],
                vec![0xAB, 0x01, 0x00, 0x03, 0x45, 0x13, 0x05, 0x05, 0x30],
                vec![0xAB, 0x01, 0x00, 0x03, 0xD5, 0x17, 0x05, 0x08, 0x30],
                vec![0xAB, 0x01, 0x00, 0x03, 0x45, 0x16, 0x05, 0x09, 0x30],
                vec![0xAB, 0x01, 0x00, 0x03, 0x85, 0x14, 0x05, 0x0D, 0x30],
                vec![0xAB, 0x01, 0x00, 0x03, 0xB5, 0x16, 0x05, 0x0A, 0x30],
            ]
        );
    }

    #[test]
    fn names_the_data_key_a_watch_lists_for_a_history() {
        assert_eq!(History::BloodOxygen.data_key(), 0x0509);
    }

    #[test]
    fn converts_device_time_to_an_instant_with_the_offset() {
        assert_eq!(
            NOVEMBER_29_2026_08_00_LOCAL.instant(UtcOffset { minutes: 330 }),
            Some(UnixSeconds(1_795_919_400))
        );
    }

    #[test]
    fn decodes_heart_rate_records() {
        let payload = [
            0x32, 0x9E, 0x98, 0x00, 72, 0x00, 0x32, 0x9E, 0x99, 0x2C, 80, 0x00,
        ];

        assert_eq!(
            decode_heart_rate_records(&payload),
            Ok(vec![
                HeartRateRecord {
                    at: NOVEMBER_29_2026_08_00_LOCAL,
                    bpm: 72
                },
                HeartRateRecord {
                    at: DeviceTime(849_254_700),
                    bpm: 80
                },
            ])
        );
    }

    #[test]
    fn decodes_the_running_daily_step_total_as_u24_big_endian() {
        let payload = [
            0x32, 0x9E, 0x98, 0x00, 0x08, 0x01, 0x86, 0xA0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];

        assert_eq!(
            decode_activity_records(&payload).map(|records| records[0].daily_steps),
            Ok(100_000)
        );
    }

    #[test]
    fn decodes_the_running_calories_and_distance_as_i32_big_endian() {
        let payload = [
            0x32, 0x9E, 0x98, 0x00, 0x08, 0, 0, 0, 0x00, 0x03, 0xD0, 0x90, 0x00, 0x7A, 0x12, 0x00,
        ];

        assert_eq!(
            decode_activity_records(&payload).map(|records| records[0].daily_totals),
            Ok(Some(DailyTotals {
                calories: 250_000,
                distance: 8_000_000
            }))
        );
    }

    #[test]
    fn decodes_sleep_points_with_their_modes_and_movements() {
        let payload = [0x32, 0x9E, 0x98, 0x00, 0x11, 0x1A, 0x03];

        assert_eq!(
            decode_sleep_points(&payload),
            Ok(vec![SleepPoint {
                at: NOVEMBER_29_2026_08_00_LOCAL,
                mode: SleepMode::Start,
                soft: 26,
                strong: 3,
            }])
        );
    }

    #[test]
    fn maps_every_documented_sleep_mode() {
        let modes: Vec<SleepMode> = [1, 2, 3, 8, 9, 17, 34, 4]
            .into_iter()
            .map(SleepMode::from)
            .collect();

        assert_eq!(
            modes,
            vec![
                SleepMode::Deep,
                SleepMode::Light,
                SleepMode::Awake,
                SleepMode::Nap,
                SleepMode::Rem,
                SleepMode::Start,
                SleepMode::End,
                SleepMode::Other(4)
            ]
        );
    }

    #[test]
    fn rejects_a_payload_that_splits_a_record() {
        assert_eq!(
            decode_heart_rate_records(&[0; 7]),
            Err(Error::InvalidRecordLength {
                length: 7,
                record_length: 6
            })
        );
    }

    #[test]
    fn decodes_blood_pressure_records() {
        let payload = [0x32, 0x9E, 0x98, 0x00, 120, 80];

        assert_eq!(
            decode_blood_pressure_records(&payload),
            Ok(vec![BloodPressureRecord {
                at: NOVEMBER_29_2026_08_00_LOCAL,
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            }])
        );
    }

    #[test]
    fn decodes_the_temperature_as_signed_big_endian_tenths() {
        let payload = [0x32, 0x9E, 0x98, 0x00, 0xFF, 0xFB];

        assert_eq!(
            decode_temperature_records(&payload),
            Ok(vec![TemperatureRecord {
                at: NOVEMBER_29_2026_08_00_LOCAL,
                deci_celsius: -5
            }])
        );
    }

    #[test]
    fn decodes_blood_oxygen_records() {
        let payload = [0x32, 0x9E, 0x98, 0x00, 97, 0x00];

        assert_eq!(
            decode_blood_oxygen_records(&payload),
            Ok(vec![BloodOxygenRecord {
                at: NOVEMBER_29_2026_08_00_LOCAL,
                percent: 97
            }])
        );
    }

    #[test]
    fn decodes_stress_records() {
        let payload = [0x32, 0x9E, 0x98, 0x00, 45, 0x00];

        assert_eq!(
            decode_stress_records(&payload),
            Ok(vec![StressRecord {
                at: NOVEMBER_29_2026_08_00_LOCAL,
                score: 45
            }])
        );
    }

    #[test]
    fn rejects_stress_records_that_split_a_record() {
        assert_eq!(
            decode_stress_records(&[0; 5]),
            Err(Error::InvalidRecordLength {
                length: 5,
                record_length: 6
            })
        );
    }

    #[test]
    fn gives_the_stress_score_unchanged() {
        let record = StressRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            score: 45,
        };

        assert_eq!(
            record.sample(INDIA),
            Ok(Some(reading(Measurement::Stress { score: 45 })))
        );
    }

    #[test]
    fn keeps_a_stress_of_exactly_100() {
        let record = StressRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            score: 100,
        };

        assert_eq!(
            record.sample(INDIA),
            Ok(Some(reading(Measurement::Stress { score: 100 })))
        );
    }

    #[test]
    fn drops_a_stress_above_100() {
        let record = StressRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            score: 101,
        };

        assert_eq!(record.sample(INDIA), Ok(None));
    }

    #[test]
    fn decodes_heart_rate_variability_records() {
        let payload = [0x32, 0x9E, 0x98, 0x00, 48, 55];

        assert_eq!(
            decode_heart_rate_variability_records(&payload),
            Ok(vec![HeartRateVariabilityRecord {
                at: NOVEMBER_29_2026_08_00_LOCAL,
                milliseconds: 48
            }])
        );
    }

    #[test]
    fn rejects_heart_rate_variability_records_that_split_a_record() {
        assert_eq!(
            decode_heart_rate_variability_records(&[0; 7]),
            Err(Error::InvalidRecordLength {
                length: 7,
                record_length: 6
            })
        );
    }

    #[test]
    fn gives_the_heart_rate_variability_in_milliseconds_unscaled() {
        let record = HeartRateVariabilityRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            milliseconds: 255,
        };

        assert_eq!(
            record.sample(INDIA),
            Ok(Some(reading(Measurement::HeartRateVariability {
                milliseconds: 255
            })))
        );
    }

    #[test]
    fn drops_a_heart_rate_variability_of_zero() {
        let record = HeartRateVariabilityRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            milliseconds: 0,
        };

        assert_eq!(record.sample(INDIA), Ok(None));
    }

    #[test]
    fn places_a_heart_rate_record_at_its_instant() {
        let record = HeartRateRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            bpm: 72,
        };

        assert_eq!(
            record.sample(INDIA),
            Ok(reading(Measurement::HeartRate { bpm: 72 }))
        );
    }

    #[test]
    fn reports_a_record_time_past_2106() {
        let record = HeartRateRecord {
            at: DeviceTime(u32::MAX),
            bpm: 72,
        };

        assert_eq!(record.sample(INDIA), Err(InstantOutOfRange));
    }

    #[test]
    fn gives_blood_pressure_in_millimetres_of_mercury() {
        let record = BloodPressureRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            systolic_mmhg: 120,
            diastolic_mmhg: 80,
        };

        assert_eq!(
            record.sample(INDIA),
            Ok(reading(Measurement::BloodPressure {
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            }))
        );
    }

    #[test]
    fn gives_the_temperature_in_tenths_of_a_degree() {
        let record = TemperatureRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            deci_celsius: 365,
        };

        assert_eq!(
            record.sample(INDIA),
            Ok(Some(reading(Measurement::SkinTemperature {
                deci_celsius: 365
            })))
        );
    }

    #[test]
    fn drops_a_temperature_below_zero() {
        let record = TemperatureRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            deci_celsius: -5,
        };

        assert_eq!(record.sample(INDIA), Ok(None));
    }

    #[test]
    fn gives_the_oxygen_saturation_in_percent() {
        let record = BloodOxygenRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            percent: 97,
        };

        assert_eq!(
            record.sample(INDIA),
            Ok(Some(reading(Measurement::OxygenSaturation { percent: 97 })))
        );
    }

    #[test]
    fn drops_a_negative_oxygen_saturation() {
        let record = BloodOxygenRecord {
            at: NOVEMBER_29_2026_08_00_LOCAL,
            percent: -1,
        };

        assert_eq!(record.sample(INDIA), Ok(None));
    }

    #[test]
    fn counts_the_first_steps_of_a_day_from_midnight() {
        let record = steps(NOVEMBER_29_2026_08_00_LOCAL, 1_200);

        assert_eq!(
            record.steps_since(None, INDIA),
            Ok(step_sample(MIDNIGHT_INSTANT, 1_200))
        );
    }

    #[test]
    fn counts_steps_since_the_previous_record_of_the_day() {
        let previous = steps(NOVEMBER_29_2026_07_00_LOCAL, 1_000);
        let record = steps(NOVEMBER_29_2026_08_00_LOCAL, 1_200);

        assert_eq!(
            record.steps_since(Some(previous), INDIA),
            Ok(step_sample(SEVEN_AM_INSTANT, 200))
        );
    }

    #[test]
    fn counts_from_midnight_after_a_record_of_the_day_before() {
        let previous = steps(NOVEMBER_28_2026_23_00_LOCAL, 9_000);
        let record = steps(NOVEMBER_29_2026_08_00_LOCAL, 1_200);

        assert_eq!(
            record.steps_since(Some(previous), INDIA),
            Ok(step_sample(MIDNIGHT_INSTANT, 1_200))
        );
    }

    #[test]
    fn drops_steps_when_the_daily_total_falls() {
        let previous = steps(NOVEMBER_29_2026_07_00_LOCAL, 1_500);
        let record = steps(NOVEMBER_29_2026_08_00_LOCAL, 1_200);

        assert_eq!(record.steps_since(Some(previous), INDIA), Ok(None));
    }

    #[test]
    fn drops_steps_of_a_record_older_than_the_previous_one() {
        let previous = steps(NOVEMBER_29_2026_08_00_LOCAL, 1_000);
        let record = steps(NOVEMBER_29_2026_07_00_LOCAL, 1_200);

        assert_eq!(record.steps_since(Some(previous), INDIA), Ok(None));
    }

    fn interval(start: UnixSeconds, measurement: Measurement) -> Sample {
        Sample {
            start,
            end: EIGHT_AM_INSTANT,
            measurement,
        }
    }

    #[test]
    fn counts_the_first_distance_and_energy_of_a_day_from_midnight() {
        let record = with_totals(NOVEMBER_29_2026_08_00_LOCAL, 250_000, 8_000_000);

        assert_eq!(
            record.totals_since(None, INDIA),
            Ok(vec![
                interval(MIDNIGHT_INSTANT, Measurement::Distance { meters: 800 }),
                interval(
                    MIDNIGHT_INSTANT,
                    Measurement::ActiveEnergy { joules: 104600 }
                ),
            ])
        );
    }

    #[test]
    fn counts_distance_and_energy_since_the_previous_record_of_the_day() {
        let previous = with_totals(NOVEMBER_29_2026_07_00_LOCAL, 250_000, 8_000_000);
        let record = with_totals(NOVEMBER_29_2026_08_00_LOCAL, 305_000, 9_500_000);

        assert_eq!(
            record.totals_since(Some(previous), INDIA),
            Ok(vec![
                interval(SEVEN_AM_INSTANT, Measurement::Distance { meters: 150 }),
                interval(
                    SEVEN_AM_INSTANT,
                    Measurement::ActiveEnergy { joules: 23012 }
                ),
            ])
        );
    }

    #[test]
    fn rounds_half_a_unit_up() {
        let previous = with_totals(NOVEMBER_29_2026_07_00_LOCAL, 0, 0);
        let record = with_totals(NOVEMBER_29_2026_08_00_LOCAL, 5_000, 4_999);

        assert_eq!(
            record
                .totals_since(Some(previous), INDIA)
                .map(|samples| samples.iter().map(|sample| sample.measurement).collect()),
            Ok(vec![
                Measurement::Distance { meters: 0 },
                Measurement::ActiveEnergy { joules: 2092 },
            ])
        );
    }

    #[test]
    fn drops_only_the_total_that_falls() {
        let previous = with_totals(NOVEMBER_29_2026_07_00_LOCAL, 250_000, 8_000_000);
        let record = with_totals(NOVEMBER_29_2026_08_00_LOCAL, 305_000, 7_000_000);

        assert_eq!(
            record.totals_since(Some(previous), INDIA),
            Ok(vec![interval(
                SEVEN_AM_INSTANT,
                Measurement::ActiveEnergy { joules: 23012 }
            )])
        );
    }

    #[test]
    fn drops_a_negative_total() {
        let record = with_totals(NOVEMBER_29_2026_08_00_LOCAL, -1, 8_000_000);

        assert_eq!(
            record.totals_since(None, INDIA),
            Ok(vec![interval(
                MIDNIGHT_INSTANT,
                Measurement::Distance { meters: 800 }
            )])
        );
    }

    #[test]
    fn gives_no_totals_after_a_record_saved_without_them() {
        let previous = steps(NOVEMBER_29_2026_07_00_LOCAL, 1_000);
        let record = with_totals(NOVEMBER_29_2026_08_00_LOCAL, 305_000, 9_500_000);

        assert_eq!(record.totals_since(Some(previous), INDIA), Ok(Vec::new()));
    }

    #[test]
    fn gives_no_totals_for_a_record_older_than_the_previous_one() {
        let previous = with_totals(NOVEMBER_29_2026_08_00_LOCAL, 250_000, 8_000_000);
        let record = with_totals(NOVEMBER_29_2026_07_00_LOCAL, 305_000, 9_500_000);

        assert_eq!(record.totals_since(Some(previous), INDIA), Ok(Vec::new()));
    }
}
