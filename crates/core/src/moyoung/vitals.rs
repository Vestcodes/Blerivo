use super::clock::WatchSeconds;
use super::records::single_value_records;
use super::{Error, encode_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample};
use crate::time::UtcOffset;

pub(super) const VITALS_COMMAND: u8 = 0xB9;
const MEASURE: u8 = 0x00;
const SET_TIMING: u8 = 0x01;
const RECORDS: u8 = 0x02;
const DAY_SERIES: u8 = 0x03;
const SUPPORT: u8 = 0x04;
const START: u8 = 0x00;
const STOP: u8 = 0xFF;
const ON: u8 = 1;
const OFF: u8 = 0;
const STRESS_GROUP: u8 = 0x01;
const HRV_GROUP: u8 = 0x06;
const BREATH_RATE_GROUP: u8 = 0x0A;
const REPLY_GROUP_OFFSET: u8 = 0x10;
const LAST_SCHEDULED_DAY: u8 = 1;
const HEADER_LENGTH: usize = 3;
const SUBCOMMAND_OFFSET: usize = 1;
const NOT_SUPPORTED: u8 = 0;
const HIGHEST_BREATH_RATE: u8 = i8::MAX as u8;
const LOWEST_STRESS_SCORE: u8 = 1;
const HIGHEST_STRESS_SCORE: u8 = 100;
pub(super) const LOWEST_HRV_MILLISECONDS: u8 = 1;
pub(super) const HIGHEST_HRV_MILLISECONDS: u8 = 249;

/// Values the watch computes: a 0-100 stress score, an HRV value in milliseconds, and a breath rate per minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vital {
    Stress,
    Hrv,
    BreathRate,
}

/// The vitals the watch can also measure on a schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduledVital {
    Stress,
    BreathRate,
}

impl Vital {
    /// Commands go to this group; replies and queries use it plus 0x10.
    fn group(self) -> u8 {
        match self {
            Vital::Stress => STRESS_GROUP,
            Vital::Hrv => HRV_GROUP,
            Vital::BreathRate => BREATH_RATE_GROUP,
        }
    }

    fn reply_group(self) -> u8 {
        self.group() + REPLY_GROUP_OFFSET
    }

    fn from_reply_group(group: u8) -> Option<Self> {
        [Vital::Stress, Vital::Hrv, Vital::BreathRate]
            .into_iter()
            .find(|vital| vital.reply_group() == group)
    }
}

impl From<ScheduledVital> for Vital {
    fn from(vital: ScheduledVital) -> Self {
        match vital {
            ScheduledVital::Stress => Vital::Stress,
            ScheduledVital::BreathRate => Vital::BreathRate,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VitalRecord {
    pub value: u8,
    pub at: WatchSeconds,
}

/// Stress days hold one value per 30 minutes from midnight; the breath-rate slot length is not stated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VitalContent {
    Value(u8),
    Records(Vec<VitalRecord>),
    Day { days_ago: u8, values: Vec<u8> },
    Supported(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VitalReply {
    pub vital: Vital,
    pub content: VitalContent,
}

pub fn vital_measurement_start(vital: Vital) -> Vec<u8> {
    vitals_command(&[vital.group(), MEASURE, START])
}

pub fn vital_measurement_stop(vital: Vital) -> Vec<u8> {
    vitals_command(&[vital.group(), MEASURE, STOP])
}

pub fn vital_records_request(vital: Vital) -> Vec<u8> {
    vitals_command(&[vital.reply_group(), RECORDS])
}

pub fn scheduled_vital_on_command(vital: ScheduledVital) -> Vec<u8> {
    vitals_command(&[Vital::from(vital).group(), SET_TIMING, ON])
}

pub fn scheduled_vital_off_command(vital: ScheduledVital) -> Vec<u8> {
    vitals_command(&[Vital::from(vital).group(), SET_TIMING, OFF])
}

/// The scheduled values of today (0) or yesterday (1).
pub fn scheduled_vital_day_request(vital: ScheduledVital, days_ago: u8) -> Result<Vec<u8>, Error> {
    if days_ago > LAST_SCHEDULED_DAY {
        return Err(Error::InvalidDay { day: days_ago });
    }
    Ok(vitals_command(&[
        Vital::from(vital).reply_group(),
        DAY_SERIES,
        days_ago,
    ]))
}

pub fn stress_support_request() -> Vec<u8> {
    vitals_command(&[Vital::Stress.reply_group(), SUPPORT])
}

pub fn hrv_support_request() -> Vec<u8> {
    vitals_command(&[Vital::Hrv.reply_group(), SUPPORT])
}

impl VitalRecord {
    /// The facts keep a history record only above 0 (no value) and grade a score up to 100.
    pub fn stress_sample(&self, offset: UtcOffset) -> Result<Option<Sample>, InstantOutOfRange> {
        if !(LOWEST_STRESS_SCORE..=HIGHEST_STRESS_SCORE).contains(&self.value) {
            return Ok(None);
        }
        let instant = self.at.instant(offset).ok_or(InstantOutOfRange)?;
        Ok(Some(Sample {
            start: instant,
            end: instant,
            measurement: Measurement::Stress { score: self.value },
        }))
    }

    /// The facts keep an HRV only from 1 to 249 milliseconds; its method is not part of the reading.
    pub fn hrv_sample(&self, offset: UtcOffset) -> Result<Option<Sample>, InstantOutOfRange> {
        if !(LOWEST_HRV_MILLISECONDS..=HIGHEST_HRV_MILLISECONDS).contains(&self.value) {
            return Ok(None);
        }
        let instant = self.at.instant(offset).ok_or(InstantOutOfRange)?;
        Ok(Some(Sample {
            start: instant,
            end: instant,
            measurement: Measurement::HeartRateVariability {
                milliseconds: u16::from(self.value),
            },
        }))
    }

    /// The facts store a breath rate in a signed byte, so a value above 127 is negative and has no sample.
    pub fn breath_rate_sample(
        &self,
        offset: UtcOffset,
    ) -> Result<Option<Sample>, InstantOutOfRange> {
        if self.value > HIGHEST_BREATH_RATE {
            return Ok(None);
        }
        let instant = self.at.instant(offset).ok_or(InstantOutOfRange)?;
        Ok(Some(Sample {
            start: instant,
            end: instant,
            measurement: Measurement::RespiratoryRate {
                breaths_per_minute: self.value,
            },
        }))
    }
}

/// The records of a stress reply: group, subcommand, an unread byte, then five-byte records.
pub fn decode_stress_records(payload: &[u8]) -> Result<Vec<VitalRecord>, Error> {
    decode_vital_records(payload)
}

/// The records of an HRV reply: group, subcommand, an unread byte, then five-byte records.
pub fn decode_hrv_records(payload: &[u8]) -> Result<Vec<VitalRecord>, Error> {
    decode_vital_records(payload)
}

/// Whether the watch measures HRV, from the support reply.
pub fn decode_hrv_support(payload: &[u8]) -> Result<bool, Error> {
    match decode_vital_reply(payload)? {
        VitalReply {
            vital: Vital::Hrv,
            content: VitalContent::Supported(supported),
        } => Ok(supported),
        _ => Err(Error::UnexpectedSubcommand {
            subcommand: payload[SUBCOMMAND_OFFSET],
        }),
    }
}

/// The records of a breath-rate reply: group, subcommand, an unread byte, then five-byte records.
pub fn decode_breath_rate_records(payload: &[u8]) -> Result<Vec<VitalRecord>, Error> {
    decode_vital_records(payload)
}

fn decode_vital_records(payload: &[u8]) -> Result<Vec<VitalRecord>, Error> {
    if payload.len() < HEADER_LENGTH {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum: HEADER_LENGTH,
        });
    }
    single_value_records(&payload[HEADER_LENGTH..], |value, at| VitalRecord {
        value,
        at,
    })
}

fn vitals_command(payload: &[u8]) -> Vec<u8> {
    encode_frame(VITALS_COMMAND, payload).expect("a short payload always fits a frame")
}

/// Group, subcommand and a third byte that is the value, the day, the support flag or, before records, unread.
/// Decodes only the replies the facts document: no HRV day series and no breath-rate support reply.
pub fn decode_vital_reply(payload: &[u8]) -> Result<VitalReply, Error> {
    let [group, subcommand, third, ..] = *payload else {
        return Err(Error::PayloadTooShort {
            length: payload.len(),
            minimum: HEADER_LENGTH,
        });
    };
    let vital = Vital::from_reply_group(group).ok_or(Error::UnknownVital { code: group })?;
    let after_header = &payload[HEADER_LENGTH..];
    let content = match (vital, subcommand) {
        (_, MEASURE) => VitalContent::Value(third),
        (_, RECORDS) => VitalContent::Records(single_value_records(after_header, |value, at| {
            VitalRecord { value, at }
        })?),
        (Vital::Stress | Vital::BreathRate, DAY_SERIES) => VitalContent::Day {
            days_ago: third,
            values: after_header.to_vec(),
        },
        (Vital::Stress | Vital::Hrv, SUPPORT) => VitalContent::Supported(third > NOT_SUPPORTED),
        _ => return Err(Error::UnexpectedSubcommand { subcommand }),
    };
    Ok(VitalReply { vital, content })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    #[test]
    fn builds_the_documented_stress_start() {
        assert_eq!(
            vital_measurement_start(Vital::Stress),
            vec![0xFE, 0xEA, 0x10, 0x08, 0xB9, 0x01, 0x00, 0x00]
        );
    }

    #[test]
    fn builds_the_documented_hrv_start() {
        assert_eq!(
            vital_measurement_start(Vital::Hrv),
            vec![0xFE, 0xEA, 0x10, 0x08, 0xB9, 0x06, 0x00, 0x00]
        );
    }

    #[test]
    fn builds_the_documented_breath_rate_start() {
        assert_eq!(
            vital_measurement_start(Vital::BreathRate),
            vec![0xFE, 0xEA, 0x10, 0x08, 0xB9, 0x0A, 0x00, 0x00]
        );
    }

    #[test]
    fn stops_a_measurement_with_ff() {
        assert_eq!(
            vital_measurement_stop(Vital::Hrv),
            vec![0xFE, 0xEA, 0x10, 0x08, 0xB9, 0x06, 0x00, 0xFF]
        );
    }

    #[test]
    fn builds_the_documented_stress_records_query() {
        assert_eq!(
            vital_records_request(Vital::Stress),
            vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x11, 0x02]
        );
    }

    #[test]
    fn builds_the_documented_hrv_records_query() {
        assert_eq!(
            vital_records_request(Vital::Hrv),
            vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x16, 0x02]
        );
    }

    #[test]
    fn builds_the_documented_breath_rate_records_query() {
        assert_eq!(
            vital_records_request(Vital::BreathRate),
            vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x1A, 0x02]
        );
    }

    #[test]
    fn switches_scheduled_stress_on() {
        assert_eq!(
            scheduled_vital_on_command(ScheduledVital::Stress),
            vec![0xFE, 0xEA, 0x10, 0x08, 0xB9, 0x01, 0x01, 0x01]
        );
    }

    #[test]
    fn switches_scheduled_breath_rate_off() {
        assert_eq!(
            scheduled_vital_off_command(ScheduledVital::BreathRate),
            vec![0xFE, 0xEA, 0x10, 0x08, 0xB9, 0x0A, 0x01, 0x00]
        );
    }

    #[test]
    fn asks_yesterdays_scheduled_breath_rate_in_the_reply_group() {
        assert_eq!(
            scheduled_vital_day_request(ScheduledVital::BreathRate, 1),
            Ok(vec![0xFE, 0xEA, 0x10, 0x08, 0xB9, 0x1A, 0x03, 0x01])
        );
    }

    #[test]
    fn rejects_a_scheduled_day_before_yesterday() {
        assert_eq!(
            scheduled_vital_day_request(ScheduledVital::Stress, 2),
            Err(Error::InvalidDay { day: 2 })
        );
    }

    #[test]
    fn builds_the_documented_stress_support_query() {
        assert_eq!(
            stress_support_request(),
            vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x11, 0x04]
        );
    }

    #[test]
    fn builds_the_documented_hrv_support_query() {
        assert_eq!(
            hrv_support_request(),
            vec![0xFE, 0xEA, 0x10, 0x07, 0xB9, 0x16, 0x04]
        );
    }

    #[test]
    fn reads_a_single_breath_rate() {
        assert_eq!(
            decode_vital_reply(&[0x1A, 0x00, 16]),
            Ok(VitalReply {
                vital: Vital::BreathRate,
                content: VitalContent::Value(16)
            })
        );
    }

    #[test]
    fn reads_five_byte_hrv_records_after_the_unread_byte() {
        let payload = [0x16, 0x02, 0x07, 42, 0x00, 0x6B, 0x0B, 0x6B];

        assert_eq!(
            decode_vital_reply(&payload),
            Ok(VitalReply {
                vital: Vital::Hrv,
                content: VitalContent::Records(vec![VitalRecord {
                    value: 42,
                    at: WatchSeconds(1_795_910_400)
                }])
            })
        );
    }

    #[test]
    fn rejects_records_that_split_a_record() {
        assert_eq!(
            decode_vital_reply(&[0x11, 0x02, 0x00, 42, 0x00]),
            Err(Error::InvalidRecordLength {
                length: 2,
                record_length: 5
            })
        );
    }

    #[test]
    fn reads_a_stress_day_series_after_the_day() {
        assert_eq!(
            decode_vital_reply(&[0x11, 0x03, 0x01, 30, 0, 45]),
            Ok(VitalReply {
                vital: Vital::Stress,
                content: VitalContent::Day {
                    days_ago: 1,
                    values: vec![30, 0, 45]
                }
            })
        );
    }

    #[test]
    fn reads_a_support_byte_above_zero_as_supported() {
        assert_eq!(
            decode_vital_reply(&[0x16, 0x04, 0x01]).map(|reply| reply.content),
            Ok(VitalContent::Supported(true))
        );
    }

    #[test]
    fn reads_support_byte_zero_as_unsupported() {
        assert_eq!(
            decode_vital_reply(&[0x11, 0x04, 0x00]).map(|reply| reply.content),
            Ok(VitalContent::Supported(false))
        );
    }

    #[test]
    fn rejects_an_hrv_day_series_the_facts_do_not_document() {
        assert_eq!(
            decode_vital_reply(&[0x16, 0x03, 0x00, 30]),
            Err(Error::UnexpectedSubcommand { subcommand: 3 })
        );
    }

    #[test]
    fn rejects_a_breath_rate_support_reply_the_facts_do_not_document() {
        assert_eq!(
            decode_vital_reply(&[0x1A, 0x04, 0x01]),
            Err(Error::UnexpectedSubcommand { subcommand: 4 })
        );
    }

    #[test]
    fn rejects_a_reply_in_a_command_group() {
        assert_eq!(
            decode_vital_reply(&[0x01, 0x00, 30]),
            Err(Error::UnknownVital { code: 1 })
        );
    }

    #[test]
    fn rejects_a_reply_without_its_third_byte() {
        assert_eq!(
            decode_vital_reply(&[0x11, 0x00]),
            Err(Error::PayloadTooShort {
                length: 2,
                minimum: 3
            })
        );
    }

    const EIGHT_AM_WATCH: WatchSeconds = WatchSeconds(1_795_910_400);
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn breath_rate_at_eight(value: u8) -> VitalRecord {
        VitalRecord {
            value,
            at: EIGHT_AM_WATCH,
        }
    }

    #[test]
    fn reads_breath_rate_records_after_the_unread_byte() {
        let payload = [
            0x1A, 0x02, 0x07, 16, 0x00, 0x6B, 0x0B, 0x6B, 18, 0x18, 0x80, 0x0B, 0x6B,
        ];

        assert_eq!(
            decode_breath_rate_records(&payload),
            Ok(vec![
                breath_rate_at_eight(16),
                VitalRecord {
                    value: 18,
                    at: WatchSeconds(1_795_915_800)
                }
            ])
        );
    }

    #[test]
    fn rejects_a_breath_rate_reply_without_its_header() {
        assert_eq!(
            decode_breath_rate_records(&[0x1A, 0x02]),
            Err(Error::PayloadTooShort {
                length: 2,
                minimum: 3
            })
        );
    }

    #[test]
    fn places_a_breath_rate_at_its_watch_time() {
        assert_eq!(
            breath_rate_at_eight(16).breath_rate_sample(INDIA),
            Ok(Some(Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::RespiratoryRate {
                    breaths_per_minute: 16
                }
            }))
        );
    }

    #[test]
    fn keeps_the_highest_value_a_signed_byte_holds() {
        assert!(matches!(
            breath_rate_at_eight(127).breath_rate_sample(INDIA),
            Ok(Some(_))
        ));
    }

    #[test]
    fn drops_a_breath_rate_that_is_negative_as_a_signed_byte() {
        assert_eq!(
            breath_rate_at_eight(128).breath_rate_sample(INDIA),
            Ok(None)
        );
    }

    #[test]
    fn reads_stress_records_after_the_unread_byte() {
        let payload = [0x11, 0x02, 0x07, 45, 0x00, 0x6B, 0x0B, 0x6B];

        assert_eq!(
            decode_stress_records(&payload),
            Ok(vec![breath_rate_at_eight(45)])
        );
    }

    #[test]
    fn rejects_a_stress_reply_without_its_header() {
        assert_eq!(
            decode_stress_records(&[0x11]),
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 3
            })
        );
    }

    #[test]
    fn places_a_stress_score_at_its_watch_time() {
        assert_eq!(
            breath_rate_at_eight(45).stress_sample(INDIA),
            Ok(Some(Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::Stress { score: 45 }
            }))
        );
    }

    #[test]
    fn keeps_the_lowest_and_highest_stress_scores() {
        assert!([1, 100].into_iter().all(|score| matches!(
            breath_rate_at_eight(score).stress_sample(INDIA),
            Ok(Some(_))
        )));
    }

    #[test]
    fn drops_a_stress_score_of_zero() {
        assert_eq!(breath_rate_at_eight(0).stress_sample(INDIA), Ok(None));
    }

    #[test]
    fn drops_a_stress_score_above_one_hundred() {
        assert_eq!(breath_rate_at_eight(101).stress_sample(INDIA), Ok(None));
    }

    fn hrv_record(value: u8) -> VitalRecord {
        VitalRecord {
            value,
            at: EIGHT_AM_WATCH,
        }
    }

    #[test]
    fn reads_hrv_records_after_the_unread_byte() {
        let payload = [0x16, 0x02, 0x07, 48, 0x00, 0x6B, 0x0B, 0x6B];

        assert_eq!(decode_hrv_records(&payload), Ok(vec![hrv_record(48)]));
    }

    #[test]
    fn rejects_an_hrv_reply_without_its_header() {
        assert_eq!(
            decode_hrv_records(&[0x16, 0x02]),
            Err(Error::PayloadTooShort {
                length: 2,
                minimum: 3
            })
        );
    }

    #[test]
    fn reads_an_hrv_support_flag_above_zero_as_supported() {
        assert_eq!(decode_hrv_support(&[0x16, 0x04, 0x01]), Ok(true));
    }

    #[test]
    fn reads_an_hrv_support_flag_of_zero_as_unsupported() {
        assert_eq!(decode_hrv_support(&[0x16, 0x04, 0x00]), Ok(false));
    }

    #[test]
    fn rejects_an_hrv_support_reply_that_is_a_stress_support_reply() {
        assert_eq!(
            decode_hrv_support(&[0x11, 0x04, 0x01]),
            Err(Error::UnexpectedSubcommand { subcommand: 4 })
        );
    }

    #[test]
    fn anchors_an_hrv_at_the_record_time() {
        assert_eq!(
            hrv_record(48).hrv_sample(INDIA),
            Ok(Some(Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::HeartRateVariability { milliseconds: 48 },
            }))
        );
    }

    #[test]
    fn keeps_the_hrv_bounds_of_1_and_249() {
        let milliseconds = [1, 249].map(|value| {
            hrv_record(value)
                .hrv_sample(INDIA)
                .map(|sample| sample.map(|sample| sample.measurement))
        });

        assert_eq!(
            milliseconds,
            [
                Ok(Some(Measurement::HeartRateVariability { milliseconds: 1 })),
                Ok(Some(Measurement::HeartRateVariability {
                    milliseconds: 249
                })),
            ]
        );
    }

    #[test]
    fn skips_an_hrv_of_zero_and_above_249() {
        assert_eq!(
            [0, 250].map(|value| hrv_record(value).hrv_sample(INDIA)),
            [Ok(None), Ok(None)]
        );
    }
}
