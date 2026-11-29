use super::history::History;
use crate::jstyle::{Error, HistoryBatch, decode_history};
use crate::readings::{
    InstantOutOfRange, Measurement, Sample, blood_pressure_reading, instant_sample,
};
use crate::time::{LocalDateTime, UtcOffset};

const NO_VALUE: u8 = 0;
const HIGHEST_STRESS: u8 = 100;

/// HRV is milliseconds of an unstated method and stress a 1-100 score; vascular aging has no stated unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VitalsRecord {
    pub at: LocalDateTime,
    pub hrv: u8,
    pub vascular_aging: u8,
    pub bpm: u8,
    pub stress: u8,
    pub systolic_mmhg: u8,
    pub diastolic_mmhg: u8,
}

impl VitalsRecord {
    /// The HRV, stress and blood pressure the record holds; 0 means no value, and a stress above 100 is outside
    /// the scale.
    pub fn samples(&self, offset: UtcOffset) -> Result<Vec<Sample>, InstantOutOfRange> {
        [
            self.convert_hrv(),
            self.convert_stress(),
            self.convert_blood_pressure(),
        ]
        .into_iter()
        .flatten()
        .map(|measurement| instant_sample(self.at, offset, measurement))
        .collect()
    }

    fn convert_hrv(&self) -> Option<Measurement> {
        (self.hrv != NO_VALUE).then_some(Measurement::HeartRateVariability {
            milliseconds: u16::from(self.hrv),
        })
    }

    fn convert_stress(&self) -> Option<Measurement> {
        (self.stress != NO_VALUE && self.stress <= HIGHEST_STRESS)
            .then_some(Measurement::Stress { score: self.stress })
    }
}

impl VitalsRecord {
    /// The vendor app files byte 13 as systolic and byte 12 as diastolic, against the facts' field table, so a pair
    /// whose systolic does not exceed its diastolic is left out rather than guessed.
    fn convert_blood_pressure(&self) -> Option<Measurement> {
        blood_pressure_reading(self.systolic_mmhg, self.diastolic_mmhg)
            .filter(|_| self.systolic_mmhg > self.diastolic_mmhg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spo2Record {
    pub at: LocalDateTime,
    pub percent: u8,
}

impl Spo2Record {
    pub fn sample(&self, offset: UtcOffset) -> Result<Sample, InstantOutOfRange> {
        instant_sample(
            self.at,
            offset,
            Measurement::OxygenSaturation {
                percent: self.percent,
            },
        )
    }
}

pub fn decode_vitals(notification: &[u8]) -> Result<HistoryBatch<VitalsRecord>, Error> {
    decode_history(
        notification,
        History::Vitals as u8,
        |at,
         [
            hrv,
            vascular_aging,
            bpm,
            stress,
            systolic_mmhg,
            diastolic_mmhg,
        ]| {
            Ok(VitalsRecord {
                at,
                hrv,
                vascular_aging,
                bpm,
                stress,
                systolic_mmhg,
                diastolic_mmhg,
            })
        },
    )
}

pub fn decode_spo2(notification: &[u8]) -> Result<HistoryBatch<Spo2Record>, Error> {
    decode_history(notification, History::Spo2 as u8, |at, [percent]| {
        Ok(Spo2Record { at, percent })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    fn at(hour: u8, minute: u8, second: u8) -> LocalDateTime {
        LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour,
            minute,
            second,
        }
    }

    #[test]
    fn decodes_a_vitals_record() {
        let record = [
            0x56, 0x06, 0x00, 0x26, 0x11, 0x29, 0x09, 0x00, 0x10, 0x2D, 0x1E, 0x46, 0x19, 0x78,
            0x50,
        ];

        assert_eq!(
            decode_vitals(&record).map(|batch| batch.records),
            Ok(vec![VitalsRecord {
                at: at(9, 0, 10),
                hrv: 45,
                vascular_aging: 30,
                bpm: 70,
                stress: 25,
                systolic_mmhg: 120,
                diastolic_mmhg: 80,
            }])
        );
    }

    #[test]
    fn decodes_an_spo2_record() {
        let record = [0x60, 0x05, 0x00, 0x26, 0x11, 0x29, 0x08, 0x20, 0x45, 0x61];

        assert_eq!(
            decode_spo2(&record).map(|batch| batch.records),
            Ok(vec![Spo2Record {
                at: at(8, 20, 45),
                percent: 97,
            }])
        );
    }

    #[test]
    fn turns_an_spo2_reading_into_an_instant_sample() {
        let record = Spo2Record {
            at: at(8, 20, 45),
            percent: 97,
        };

        assert_eq!(
            record.sample(UtcOffset { minutes: 330 }),
            Ok(Sample {
                start: UnixSeconds(1_795_920_645),
                end: UnixSeconds(1_795_920_645),
                measurement: Measurement::OxygenSaturation { percent: 97 },
            })
        );
    }

    fn vitals(hrv: u8, stress: u8) -> VitalsRecord {
        vitals_with_pressure(hrv, stress, 120, 80)
    }

    fn vitals_with_pressure(
        hrv: u8,
        stress: u8,
        systolic_mmhg: u8,
        diastolic_mmhg: u8,
    ) -> VitalsRecord {
        VitalsRecord {
            at: at(9, 0, 10),
            hrv,
            vascular_aging: 30,
            bpm: 70,
            stress,
            systolic_mmhg,
            diastolic_mmhg,
        }
    }

    fn measurements(record: &VitalsRecord) -> Vec<Measurement> {
        record
            .samples(UtcOffset { minutes: 330 })
            .unwrap()
            .into_iter()
            .map(|sample| sample.measurement)
            .collect()
    }

    #[test]
    fn turns_a_vitals_record_into_hrv_stress_and_blood_pressure_instants() {
        assert_eq!(
            vitals(45, 25).samples(UtcOffset { minutes: 330 }),
            Ok(vec![
                Sample {
                    start: UnixSeconds(1_795_923_010),
                    end: UnixSeconds(1_795_923_010),
                    measurement: Measurement::HeartRateVariability { milliseconds: 45 },
                },
                Sample {
                    start: UnixSeconds(1_795_923_010),
                    end: UnixSeconds(1_795_923_010),
                    measurement: Measurement::Stress { score: 25 },
                },
                Sample {
                    start: UnixSeconds(1_795_923_010),
                    end: UnixSeconds(1_795_923_010),
                    measurement: Measurement::BloodPressure {
                        systolic_mmhg: 120,
                        diastolic_mmhg: 80
                    },
                },
            ])
        );
    }

    #[test]
    fn skips_an_hrv_of_zero() {
        assert_eq!(
            measurements(&vitals(0, 25))[0],
            Measurement::Stress { score: 25 }
        );
    }

    #[test]
    fn skips_a_stress_of_zero() {
        assert_eq!(
            measurements(&vitals(45, 0))[1],
            Measurement::BloodPressure {
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            }
        );
    }

    #[test]
    fn keeps_a_stress_of_exactly_100() {
        assert_eq!(
            measurements(&vitals(0, 100))[0],
            Measurement::Stress { score: 100 }
        );
    }

    #[test]
    fn skips_a_stress_above_100() {
        assert_eq!(measurements(&vitals(0, 101)).len(), 1);
    }

    #[test]
    fn skips_a_blood_pressure_of_zero() {
        assert_eq!(
            measurements(&vitals_with_pressure(0, 0, 0, 0)),
            Vec::<Measurement>::new()
        );
    }

    #[test]
    fn skips_a_blood_pressure_whose_systolic_does_not_exceed_its_diastolic() {
        assert_eq!(
            measurements(&vitals_with_pressure(0, 0, 80, 120)),
            Vec::<Measurement>::new()
        );
    }
}
