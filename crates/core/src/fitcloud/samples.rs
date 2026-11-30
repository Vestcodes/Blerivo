use super::{
    BloodPressureRecord, EcgRecord, HeartRateRecord, MeasuredBloodPressure, MeasuredTemperature,
    MeasuredValue, RecordTime, RespirationRecord, SleepChange, SleepSlot, Spo2Record, StepRecord,
    StressRecord, TemperatureRecord,
};
use crate::readings::{
    EcgRecording, InstantOutOfRange, Measurement, Sample, blood_pressure_reading,
    divide_rounding_half_up, instant_sample, joules_from_calories,
};
use crate::time::{UnixSeconds, UtcOffset};

const SLEEP_SLOT_SECONDS: u32 = 5 * 60;
const CENTIMETRES_PER_METRE: u32 = 100;
const HIGHEST_STRESS_SCORE: u8 = 100;
const CENTI_CELSIUS_PER_DECI_CELSIUS: u32 = 10;

/// Each slot covers the 5 minutes that end at its time.
pub fn sleep_slot_samples(
    slots: &[SleepSlot],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    slots
        .iter()
        .map(|slot| {
            let end = slot.ends_at.instant(offset).ok_or(InstantOutOfRange)?;
            let start = end
                .0
                .checked_sub(SLEEP_SLOT_SECONDS)
                .ok_or(InstantOutOfRange)?;
            Ok(Sample {
                start: UnixSeconds(start),
                end,
                measurement: Measurement::Sleep(slot.stage),
            })
        })
        .collect()
}

/// Every night on its own: each change ends the stage it names, so a night's first mark only opens it.
pub fn sleep_change_samples(
    nights: &[Vec<SleepChange>],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut samples = Vec::new();
    for night in nights {
        samples.extend(night_samples(night, offset)?);
    }
    Ok(samples)
}

/// Like the vendor app, a change earlier than the one before it is dropped and one at the same time yields
/// no sample.
fn night_samples(
    night: &[SleepChange],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut samples = Vec::new();
    let mut opened_at: Option<UnixSeconds> = None;
    for change in night {
        let ends_at = change.ends_at.instant(offset).ok_or(InstantOutOfRange)?;
        match opened_at {
            Some(start) if ends_at < start => continue,
            Some(start) if start < ends_at => samples.push(Sample {
                start,
                end: ends_at,
                measurement: Measurement::Sleep(change.stage),
            }),
            _ => {}
        }
        opened_at = Some(ends_at);
    }
    Ok(samples)
}

/// Heart-rate history (type 3) as instant samples at each record time.
pub fn heart_rate_samples(
    records: &[HeartRateRecord],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .map(|record| {
            record_sample(
                record.at,
                offset,
                Measurement::HeartRate { bpm: record.bpm },
            )
        })
        .collect()
}

/// SpO2 history (type 4) as instant samples at each record time.
pub fn spo2_samples(
    records: &[Spo2Record],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .map(|record| {
            let measurement = Measurement::OxygenSaturation {
                percent: record.percent,
            };
            record_sample(record.at, offset, measurement)
        })
        .collect()
}

/// Step history (type 1) as instant readings at each record time: the count, then the distance in metres and the
/// active energy in joules when the layout carries them. The facts do not say whether a
/// reading covers the interval before or after its record time.
pub fn step_samples(
    records: &[StepRecord],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    let mut samples = Vec::new();
    for record in records {
        let readings = [
            Some(Measurement::StepCount(u32::from(record.steps))),
            record.distance_centimetres.map(distance),
            record.calories.map(active_energy),
        ];
        for measurement in readings.into_iter().flatten() {
            samples.push(record_sample(record.at, offset, measurement)?);
        }
    }
    Ok(samples)
}

fn distance(centimetres: u16) -> Measurement {
    Measurement::Distance {
        meters: rounded_quotient(u32::from(centimetres), CENTIMETRES_PER_METRE),
    }
}

fn active_energy(millikilocalories: u16) -> Measurement {
    Measurement::ActiveEnergy {
        joules: joules_from_calories(u32::from(millikilocalories)),
    }
}

fn rounded_quotient(dividend: u32, divisor: u32) -> u32 {
    (dividend + divisor / 2) / divisor
}

/// Stress history (type 18) as instant scores; a score above 100 is not a score.
pub fn stress_samples(
    records: &[StressRecord],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .filter(|record| record.score <= HIGHEST_STRESS_SCORE)
        .map(|record| {
            let measurement = Measurement::Stress {
                score: record.score,
            };
            record_sample(record.at, offset, measurement)
        })
        .collect()
}

/// Respiratory-rate history (type 6) as instant rates.
pub fn respiration_samples(
    records: &[RespirationRecord],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .map(|record| {
            let measurement = Measurement::RespiratoryRate {
                breaths_per_minute: record.breaths_per_minute,
            };
            record_sample(record.at, offset, measurement)
        })
        .collect()
}

/// Measured heart rates (types 131 and 254) as instant samples.
pub fn measured_heart_rate_samples(
    values: &[MeasuredValue],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    values
        .iter()
        .map(|value| {
            instant_sample(
                value.at,
                offset,
                Measurement::HeartRate { bpm: value.value },
            )
        })
        .collect()
}

/// Measured SpO2 (type 132) as instant samples.
pub fn measured_spo2_samples(
    values: &[MeasuredValue],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    values
        .iter()
        .map(|value| {
            let measurement = Measurement::OxygenSaturation {
                percent: value.value,
            };
            instant_sample(value.at, offset, measurement)
        })
        .collect()
}

/// Blood-pressure history (type 5) as instant samples; a pair with a zero is no reading.
pub fn blood_pressure_samples(
    records: &[BloodPressureRecord],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .filter_map(|record| {
            let reading = blood_pressure_reading(record.systolic_mmhg, record.diastolic_mmhg)?;
            Some(record_sample(record.at, offset, reading))
        })
        .collect()
}

/// Measured blood pressures (type 133) as instant samples; a pair with a zero is no reading.
pub fn measured_blood_pressure_samples(
    records: &[MeasuredBloodPressure],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .filter_map(|record| {
            let reading = blood_pressure_reading(record.systolic_mmhg, record.diastolic_mmhg)?;
            Some(instant_sample(record.at, offset, reading))
        })
        .collect()
}

/// The wrist temperature of temperature history (type 17) as skin temperature; the body temperature has no
/// reading to carry it.
pub fn temperature_samples(
    records: &[TemperatureRecord],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .filter_map(|record| {
            let reading = skin_temperature(record.wrist_centi_celsius)?;
            Some(record_sample(record.at, offset, reading))
        })
        .collect()
}

/// The wrist temperature of measured temperatures (type 145) as skin temperature.
pub fn measured_temperature_samples(
    records: &[MeasuredTemperature],
    offset: UtcOffset,
) -> Result<Vec<Sample>, InstantOutOfRange> {
    records
        .iter()
        .filter_map(|record| {
            let reading = skin_temperature(record.wrist_centi_celsius)?;
            Some(instant_sample(record.at, offset, reading))
        })
        .collect()
}

/// Hundredths of a degree to tenths, halves up; a temperature of zero or below is no wrist reading.
fn skin_temperature(centi_celsius: i16) -> Option<Measurement> {
    let centi_celsius = u32::try_from(centi_celsius)
        .ok()
        .filter(|&value| value > 0)?;
    let deci_celsius = divide_rounding_half_up(centi_celsius, CENTI_CELSIUS_PER_DECI_CELSIUS);
    Some(Measurement::SkinTemperature {
        deci_celsius: u16::try_from(deci_celsius).expect("an i16 in tenths fits a u16"),
    })
}

/// Stored ECG (type 7) in the watch's raw units; the facts give no scale.
pub fn ecg_recordings(
    records: &[EcgRecord],
    offset: UtcOffset,
) -> Result<Vec<EcgRecording>, InstantOutOfRange> {
    records
        .iter()
        .map(|record| {
            Ok(EcgRecording {
                start: record.start.instant(offset).ok_or(InstantOutOfRange)?,
                sample_rate_hz: record.sample_rate_hz(),
                raw_samples: record.samples.iter().copied().map(i32::from).collect(),
                microvolts_per_unit: None,
            })
        })
        .collect()
}

fn record_sample(
    at: RecordTime,
    offset: UtcOffset,
    measurement: Measurement,
) -> Result<Sample, InstantOutOfRange> {
    let instant = at.instant(offset).ok_or(InstantOutOfRange)?;
    Ok(Sample {
        start: instant,
        end: instant,
        measurement,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::SleepStage;
    use crate::time::{LocalDate, LocalDateTime};

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_28_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 28,
    };

    fn at(minutes: u32) -> RecordTime {
        RecordTime {
            date: NOVEMBER_28_2026,
            minutes,
        }
    }

    const NOVEMBER_28_2026_AT_23_00: UnixSeconds = UnixSeconds(1_795_887_000);
    const NOVEMBER_29_2026_08_30_15: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 8,
        minute: 30,
        second: 15,
    };

    #[test]
    fn dates_a_stored_ecg_by_its_block_start_in_local_time() {
        let record = EcgRecord {
            start: at(23 * 60),
            sample_interval_ms: 4,
            samples: vec![2_048, 0, 65_535],
        };

        assert_eq!(
            ecg_recordings(&[record], INDIA),
            Ok(vec![EcgRecording {
                start: NOVEMBER_28_2026_AT_23_00,
                sample_rate_hz: 250,
                raw_samples: vec![2_048, 0, 65_535],
                microvolts_per_unit: None,
            }])
        );
    }

    fn instant(at: UnixSeconds, measurement: Measurement) -> Sample {
        Sample {
            start: at,
            end: at,
            measurement,
        }
    }

    fn measured(value: u8) -> MeasuredValue {
        MeasuredValue {
            at: NOVEMBER_29_2026_08_30_15,
            value,
        }
    }

    fn change(minutes: u32, stage: SleepStage) -> SleepChange {
        SleepChange {
            ends_at: at(minutes),
            stage,
        }
    }

    #[test]
    fn ends_each_sleep_slot_at_its_record_time() {
        let slots = [SleepSlot {
            ends_at: at(1_410),
            stage: SleepStage::Light,
        }];

        assert_eq!(
            sleep_slot_samples(&slots, INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_888_500),
                end: UnixSeconds(1_795_888_800),
                measurement: Measurement::Sleep(SleepStage::Light),
            }])
        );
    }

    #[test]
    fn rejects_a_slot_that_would_start_before_1970() {
        let slots = [SleepSlot {
            ends_at: RecordTime {
                date: LocalDate {
                    year: 1970,
                    month: 1,
                    day: 1,
                },
                minutes: 3,
            },
            stage: SleepStage::Light,
        }];

        assert_eq!(
            sleep_slot_samples(&slots, UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }

    #[test]
    fn gives_each_interval_the_stage_of_the_change_that_ends_it_across_midnight() {
        let night = vec![
            change(1_400, SleepStage::Awake),
            change(1_420, SleepStage::Light),
            change(1_470, SleepStage::Awake),
        ];

        assert_eq!(
            sleep_change_samples(&[night], INDIA),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_888_200),
                    end: UnixSeconds(1_795_889_400),
                    measurement: Measurement::Sleep(SleepStage::Light),
                },
                Sample {
                    start: UnixSeconds(1_795_889_400),
                    end: UnixSeconds(1_795_892_400),
                    measurement: Measurement::Sleep(SleepStage::Awake),
                },
            ])
        );
    }

    #[test]
    fn skips_a_change_that_does_not_move_time_forward() {
        let night = vec![
            change(1_420, SleepStage::Light),
            change(1_420, SleepStage::Deep),
        ];

        assert_eq!(sleep_change_samples(&[night], INDIA), Ok(vec![]));
    }

    #[test]
    fn drops_a_change_earlier_than_the_one_before_it() {
        let night = vec![
            change(1_400, SleepStage::Awake),
            change(1_390, SleepStage::Deep),
            change(1_420, SleepStage::Light),
        ];

        assert_eq!(
            sleep_change_samples(&[night], INDIA),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_888_200),
                end: UnixSeconds(1_795_889_400),
                measurement: Measurement::Sleep(SleepStage::Light),
            }])
        );
    }

    #[test]
    fn leaves_the_time_between_two_nights_out() {
        let nights = [
            vec![
                change(100, SleepStage::Awake),
                change(200, SleepStage::Light),
            ],
            vec![
                change(1_000, SleepStage::Awake),
                change(1_100, SleepStage::Deep),
            ],
        ];

        assert_eq!(
            sleep_change_samples(&nights, INDIA).map(|samples| samples.len()),
            Ok(2)
        );
    }

    #[test]
    fn rejects_a_change_before_1970() {
        let night = vec![SleepChange {
            ends_at: RecordTime {
                date: LocalDate {
                    year: 1969,
                    month: 12,
                    day: 31,
                },
                minutes: 0,
            },
            stage: SleepStage::Awake,
        }];

        assert_eq!(
            sleep_change_samples(&[night], UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }

    #[test]
    fn turns_a_heart_rate_record_into_an_instant_sample() {
        let records = [HeartRateRecord {
            at: at(1_380),
            bpm: 72,
        }];

        assert_eq!(
            heart_rate_samples(&records, INDIA),
            Ok(vec![instant(
                NOVEMBER_28_2026_AT_23_00,
                Measurement::HeartRate { bpm: 72 }
            )])
        );
    }

    #[test]
    fn turns_an_spo2_record_into_an_instant_percentage() {
        let records = [Spo2Record {
            at: at(1_380),
            percent: 98,
        }];

        assert_eq!(
            spo2_samples(&records, INDIA),
            Ok(vec![instant(
                NOVEMBER_28_2026_AT_23_00,
                Measurement::OxygenSaturation { percent: 98 }
            )])
        );
    }

    #[test]
    fn turns_a_step_record_into_an_instant_count() {
        let records = [StepRecord {
            at: at(1_380),
            steps: 1_234,
            distance_centimetres: None,
            calories: None,
            active_minutes: None,
        }];

        assert_eq!(
            step_samples(&records, INDIA),
            Ok(vec![instant(
                NOVEMBER_28_2026_AT_23_00,
                Measurement::StepCount(1_234)
            )])
        );
    }

    fn step_record(distance_centimetres: Option<u16>, calories: Option<u16>) -> StepRecord {
        StepRecord {
            at: at(1_380),
            steps: 10,
            distance_centimetres,
            calories,
            active_minutes: None,
        }
    }

    fn step_measurements(record: StepRecord) -> Vec<Measurement> {
        step_samples(&[record], INDIA)
            .unwrap_or_default()
            .into_iter()
            .map(|sample| sample.measurement)
            .collect()
    }

    #[test]
    fn turns_a_step_records_distance_into_meters_at_its_time() {
        assert_eq!(
            step_samples(&[step_record(Some(250), None)], INDIA),
            Ok(vec![
                instant(NOVEMBER_28_2026_AT_23_00, Measurement::StepCount(10)),
                instant(
                    NOVEMBER_28_2026_AT_23_00,
                    Measurement::Distance { meters: 3 }
                ),
            ])
        );
    }

    #[test]
    fn rounds_a_distance_of_149_centimetres_down_to_a_meter() {
        assert_eq!(
            step_measurements(step_record(Some(149), None))[1],
            Measurement::Distance { meters: 1 }
        );
    }

    #[test]
    fn turns_a_step_records_calories_into_joules() {
        assert_eq!(
            step_measurements(step_record(None, Some(1_500)))[1],
            Measurement::ActiveEnergy { joules: 6276 }
        );
    }

    #[test]
    fn converts_499_millikilocalories_to_joules() {
        assert_eq!(
            step_measurements(step_record(None, Some(499)))[1],
            Measurement::ActiveEnergy { joules: 2088 }
        );
    }

    #[test]
    fn keeps_the_largest_distance_and_calorie_counts_within_their_types() {
        assert_eq!(
            step_measurements(step_record(Some(u16::MAX), Some(u16::MAX)))[1..],
            [
                Measurement::Distance { meters: 655 },
                Measurement::ActiveEnergy { joules: 274198 }
            ]
        );
    }

    #[test]
    fn turns_stress_records_into_instant_scores_up_to_100() {
        let records = [
            StressRecord {
                at: at(1_380),
                score: 35,
            },
            StressRecord {
                at: at(1_395),
                score: 100,
            },
        ];

        assert_eq!(
            stress_samples(&records, INDIA).map(|samples| samples.len()),
            Ok(2)
        );
    }

    #[test]
    fn skips_a_stress_score_above_100() {
        let records = [StressRecord {
            at: at(1_380),
            score: 101,
        }];

        assert_eq!(stress_samples(&records, INDIA), Ok(Vec::new()));
    }

    #[test]
    fn places_a_stress_score_at_its_record_time() {
        let records = [StressRecord {
            at: at(1_380),
            score: 35,
        }];

        assert_eq!(
            stress_samples(&records, INDIA),
            Ok(vec![instant(
                NOVEMBER_28_2026_AT_23_00,
                Measurement::Stress { score: 35 }
            )])
        );
    }

    #[test]
    fn turns_a_respiration_record_into_an_instant_rate() {
        let records = [RespirationRecord {
            at: at(1_380),
            breaths_per_minute: 16,
        }];

        assert_eq!(
            respiration_samples(&records, INDIA),
            Ok(vec![instant(
                NOVEMBER_28_2026_AT_23_00,
                Measurement::RespiratoryRate {
                    breaths_per_minute: 16
                }
            )])
        );
    }

    #[test]
    fn rejects_a_record_before_1970() {
        let records = [HeartRateRecord {
            at: RecordTime {
                date: LocalDate {
                    year: 1969,
                    month: 12,
                    day: 31,
                },
                minutes: 0,
            },
            bpm: 72,
        }];

        assert_eq!(
            heart_rate_samples(&records, UtcOffset { minutes: 0 }),
            Err(InstantOutOfRange)
        );
    }

    #[test]
    fn turns_a_measured_heart_rate_into_an_instant_sample_to_the_second() {
        assert_eq!(
            measured_heart_rate_samples(&[measured(75)], INDIA),
            Ok(vec![instant(
                UnixSeconds(1_795_921_215),
                Measurement::HeartRate { bpm: 75 }
            )])
        );
    }

    #[test]
    fn turns_a_measured_spo2_into_an_instant_percentage() {
        assert_eq!(
            measured_spo2_samples(&[measured(97)], INDIA),
            Ok(vec![instant(
                UnixSeconds(1_795_921_215),
                Measurement::OxygenSaturation { percent: 97 }
            )])
        );
    }

    const NOVEMBER_29_2026_08_30_15_UTC: UnixSeconds = UnixSeconds(1_795_921_215);

    fn blood_pressure(systolic_mmhg: u8, diastolic_mmhg: u8) -> BloodPressureRecord {
        BloodPressureRecord {
            at: at(1_380),
            systolic_mmhg,
            diastolic_mmhg,
        }
    }

    fn temperature(wrist_centi_celsius: i16) -> TemperatureRecord {
        TemperatureRecord {
            at: at(1_380),
            wrist_centi_celsius,
            body_centi_celsius: 3_660,
        }
    }

    fn deci_celsius_of(wrist_centi_celsius: i16) -> Vec<Measurement> {
        temperature_samples(&[temperature(wrist_centi_celsius)], INDIA)
            .unwrap()
            .into_iter()
            .map(|sample| sample.measurement)
            .collect()
    }

    #[test]
    fn turns_a_blood_pressure_record_into_an_instant_sample() {
        assert_eq!(
            blood_pressure_samples(&[blood_pressure(120, 80)], INDIA),
            Ok(vec![instant(
                NOVEMBER_28_2026_AT_23_00,
                Measurement::BloodPressure {
                    systolic_mmhg: 120,
                    diastolic_mmhg: 80
                }
            )])
        );
    }

    #[test]
    fn skips_a_blood_pressure_record_with_a_zero() {
        assert_eq!(
            blood_pressure_samples(&[blood_pressure(0, 80)], INDIA),
            Ok(vec![])
        );
    }

    #[test]
    fn turns_a_measured_blood_pressure_into_an_instant_sample_to_the_second() {
        let record = MeasuredBloodPressure {
            at: NOVEMBER_29_2026_08_30_15,
            systolic_mmhg: 118,
            diastolic_mmhg: 76,
        };

        assert_eq!(
            measured_blood_pressure_samples(&[record], INDIA),
            Ok(vec![instant(
                NOVEMBER_29_2026_08_30_15_UTC,
                Measurement::BloodPressure {
                    systolic_mmhg: 118,
                    diastolic_mmhg: 76
                }
            )])
        );
    }

    #[test]
    fn skips_a_measured_blood_pressure_with_a_zero() {
        let record = MeasuredBloodPressure {
            at: NOVEMBER_29_2026_08_30_15,
            systolic_mmhg: 118,
            diastolic_mmhg: 0,
        };

        assert_eq!(
            measured_blood_pressure_samples(&[record], INDIA),
            Ok(vec![])
        );
    }

    #[test]
    fn turns_a_wrist_temperature_into_tenths_of_a_degree() {
        assert_eq!(
            deci_celsius_of(3_412),
            vec![Measurement::SkinTemperature { deci_celsius: 341 }]
        );
    }

    #[test]
    fn rounds_a_wrist_temperature_of_34_55_up_to_34_6() {
        assert_eq!(
            deci_celsius_of(3_455),
            vec![Measurement::SkinTemperature { deci_celsius: 346 }]
        );
    }

    #[test]
    fn skips_a_wrist_temperature_of_zero() {
        assert_eq!(deci_celsius_of(0), Vec::<Measurement>::new());
    }

    #[test]
    fn skips_a_negative_wrist_temperature() {
        assert_eq!(deci_celsius_of(-120), Vec::<Measurement>::new());
    }

    #[test]
    fn turns_a_measured_temperature_into_an_instant_skin_temperature() {
        let record = MeasuredTemperature {
            at: NOVEMBER_29_2026_08_30_15,
            wrist_centi_celsius: 3_412,
            body_centi_celsius: 3_660,
        };

        assert_eq!(
            measured_temperature_samples(&[record], INDIA),
            Ok(vec![instant(
                NOVEMBER_29_2026_08_30_15_UTC,
                Measurement::SkinTemperature { deci_celsius: 341 }
            )])
        );
    }
}
