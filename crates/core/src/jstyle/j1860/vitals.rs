use super::history::History;
use crate::jstyle::{Error, HistoryBatch, decode_history};
use crate::readings::instant_sample;
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::{LocalDateTime, UtcOffset};

/// The vendor states no unit or scale for HRV, vascular aging or stress; its app keeps blood pressure switched off.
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
}
