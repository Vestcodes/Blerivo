use super::state::ResumeOffsets;
use super::{
    Error, HealthDataType, HealthQuery, HealthRecord, HealthReply, HistoryDay, LongFrame,
    decode_blood_pressure_day, decode_daily_activity, decode_health_reply, decode_health_size,
    decode_heart_rate_day, decode_hrv_day, decode_respiration_day, decode_sleep, decode_spo2_day,
    decode_stress_day, decode_temperature, health_size_request, health_sync_start_request,
    health_sync_stop_request, hrv_samples, spo2_samples, stress_samples,
};
use crate::readings::Sample;
use crate::session::SessionError;
use crate::time::UtcOffset;

const FIRST_SEQUENCE: u16 = 2;
const FROM_THE_FIRST_ITEM: u16 = 0;
const TODAY: u8 = 0;

/// The record types whose readings have documented units and times, in the order the vendor library syncs them.
const SYNC_ORDER: [Synced; 9] = [
    Synced::Spo2,
    Synced::Stress,
    Synced::Sleep,
    Synced::DailyActivity,
    Synced::Temperature,
    Synced::BloodPressure,
    Synced::Respiration,
    Synced::Hrv,
    Synced::HeartRate,
];

/// Stored days of each type the sync pulls after today's, while the watch says more are pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlierDays(u8);

impl EarlierDays {
    pub const fn new(days: u8) -> Self {
        EarlierDays(days)
    }
}

/// The v3 health sync: the pending size, then each synced type day by day.
pub(super) struct HealthSync {
    offset: UtcOffset,
    earlier_days: EarlierDays,
    sequence: u16,
    stage: Stage,
}

/// Each day of each type is one start and one stop.
#[derive(Clone, Copy)]
enum Stage {
    Sizing,
    Receiving(Pull),
    Closing(Pull),
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Synced {
    Spo2,
    Stress,
    Sleep,
    DailyActivity,
    Temperature,
    BloodPressure,
    Respiration,
    Hrv,
    HeartRate,
}

/// One day of one type; `earlier` counts the stored days before today, so today is 0.
#[derive(Clone, Copy)]
struct Pull {
    synced: Synced,
    earlier: u8,
}

impl HealthSync {
    pub(super) fn new(offset: UtcOffset, earlier_days: EarlierDays) -> Self {
        HealthSync {
            offset,
            earlier_days,
            sequence: FIRST_SEQUENCE,
            stage: Stage::Sizing,
        }
    }

    /// The request in flight, none once the sync is done.
    pub(super) fn request(&self, resume: &ResumeOffsets) -> Option<LongFrame> {
        match self.stage {
            Stage::Sizing => Some(health_size_request(self.sequence)),
            Stage::Receiving(pull) => Some(health_sync_start_request(
                pull.query(),
                pull.item_offset(resume),
                self.sequence,
            )),
            Stage::Closing(pull) => Some(health_sync_stop_request(pull.query(), self.sequence)),
            Stage::Done => None,
        }
    }

    /// The samples of the reply to the request in flight, or `None` for a frame that answers another request.
    /// Today's record of day-type data moves its resume offset past the items received.
    pub(super) fn take(
        &mut self,
        reply: &LongFrame,
        resume: &mut ResumeOffsets,
    ) -> Result<Option<Vec<Sample>>, SessionError> {
        let answered = self
            .request(resume)
            .is_some_and(|request| answers(&request, reply));
        answered.then(|| self.advance(reply, resume)).transpose()
    }

    fn advance(
        &mut self,
        reply: &LongFrame,
        resume: &mut ResumeOffsets,
    ) -> Result<Vec<Sample>, SessionError> {
        let (samples, next) = match self.stage {
            Stage::Sizing => (Vec::new(), sized(&reply.payload, resume)?),
            Stage::Receiving(pull) => (
                self.record_samples(pull, &reply.payload, resume)?,
                Stage::Closing(pull),
            ),
            Stage::Closing(pull) => (Vec::new(), self.stage_after(pull, &reply.payload)?),
            Stage::Done => (Vec::new(), Stage::Done),
        };
        self.stage = next;
        self.sequence = next_sequence(self.sequence);
        Ok(samples)
    }

    /// A record with no bytes after its header is a day without readings.
    fn record_samples(
        &self,
        pull: Pull,
        payload: &[u8],
        resume: &mut ResumeOffsets,
    ) -> Result<Vec<Sample>, SessionError> {
        match decode_health_reply(payload)? {
            HealthReply::Record(record) if record.bytes.is_empty() => Ok(Vec::new()),
            HealthReply::Record(record) => {
                let samples = pull.synced.samples(&record, self.offset)?;
                if pull.resumes() {
                    resume.keep(&record);
                }
                Ok(samples)
            }
            HealthReply::Stopped { .. } => Err(Error::HealthReplyOutOfStep.into()),
        }
    }

    fn stage_after(&self, pull: Pull, payload: &[u8]) -> Result<Stage, Error> {
        match decode_health_reply(payload)? {
            HealthReply::Stopped {
                more_days_pending: true,
                ..
            } if pull.earlier < self.earlier_days.0 => Ok(Stage::Receiving(pull.earlier_day())),
            HealthReply::Stopped { .. } => Ok(pull.next_type()),
            HealthReply::Record(_) => Err(Error::HealthReplyOutOfStep),
        }
    }
}

impl Synced {
    fn data_type(self) -> HealthDataType {
        match self {
            Synced::Spo2 => HealthDataType::Spo2,
            Synced::Stress => HealthDataType::Stress,
            Synced::Sleep => HealthDataType::Sleep,
            Synced::DailyActivity => HealthDataType::DailyActivity,
            Synced::Temperature => HealthDataType::Temperature,
            Synced::BloodPressure => HealthDataType::BloodPressure,
            Synced::Respiration => HealthDataType::Respiration,
            Synced::Hrv => HealthDataType::Hrv,
            Synced::HeartRate => HealthDataType::HeartRate,
        }
    }

    fn samples(
        self,
        record: &HealthRecord,
        offset: UtcOffset,
    ) -> Result<Vec<Sample>, SessionError> {
        let bytes = &record.bytes;
        let samples = match self {
            Synced::Spo2 => spo2_samples(&decode_spo2_day(bytes)?, offset)?,
            Synced::Stress => stress_samples(&decode_stress_day(bytes)?, offset)?,
            Synced::Sleep => decode_sleep(bytes)?.samples(offset)?,
            Synced::DailyActivity => daily_activity_samples(record, offset)?,
            Synced::Temperature => decode_temperature(bytes)?.samples(offset)?,
            Synced::BloodPressure => decode_blood_pressure_day(bytes)?.samples(offset)?,
            Synced::Respiration => decode_respiration_day(bytes)?.samples(offset)?,
            Synced::Hrv => hrv_samples(&decode_hrv_day(bytes)?, offset)?,
            Synced::HeartRate => decode_heart_rate_day(bytes)?.samples(offset)?,
        };
        Ok(samples)
    }

    fn next(self) -> Option<Synced> {
        SYNC_ORDER
            .iter()
            .skip_while(|&&synced| synced != self)
            .nth(1)
            .copied()
    }
}

impl Pull {
    fn today(synced: Synced) -> Self {
        Pull {
            synced,
            earlier: TODAY,
        }
    }

    fn earlier_day(self) -> Self {
        Pull {
            earlier: self.earlier + 1,
            ..self
        }
    }

    /// Only the today request of day-type data resumes from a saved offset.
    fn resumes(self) -> bool {
        self.earlier == TODAY && self.synced.data_type().is_kept_by_day()
    }

    fn item_offset(self, resume: &ResumeOffsets) -> u16 {
        self.resumes()
            .then(|| resume.item_offset(self.synced.data_type()))
            .flatten()
            .unwrap_or(FROM_THE_FIRST_ITEM)
    }

    fn next_type(self) -> Stage {
        self.synced
            .next()
            .map_or(Stage::Done, |synced| Stage::Receiving(Pull::today(synced)))
    }

    /// Today first, then the next stored day each time the watch says one is pending.
    fn query(self) -> HealthQuery {
        let day = match self.earlier {
            TODAY => HistoryDay::Today,
            _ => HistoryDay::Earlier,
        };
        HealthQuery {
            data_type: self.synced.data_type(),
            day,
        }
    }
}

/// The vendor app zeroes the saved offsets when the watch cannot size its data.
fn sized(payload: &[u8], resume: &mut ResumeOffsets) -> Result<Stage, Error> {
    decode_health_size(payload).inspect_err(|_| resume.clear())?;
    Ok(Stage::Receiving(Pull::today(SYNC_ORDER[0])))
}

/// A daily layout of version 0x10 or later is mapped only by name, so it yields no readings rather than ending the
/// sync.
fn daily_activity_samples(
    record: &HealthRecord,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    match decode_daily_activity(&record.bytes) {
        Ok(day) => {
            let first_item = record.start_offset;
            let mut samples = day.step_samples(first_item, offset)?;
            samples.extend(day.distance_samples(first_item, offset)?);
            samples.extend(day.energy_samples(first_item, offset)?);
            Ok(samples)
        }
        Err(Error::UnsupportedRecordVersion { .. }) => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

/// A reply carries the command and sequence of its request.
fn answers(request: &LongFrame, reply: &LongFrame) -> bool {
    (reply.command, reply.sequence) == (request.command, request.sequence)
}

/// The vendor counts sequences up and skips 0.
fn next_sequence(sequence: u16) -> u16 {
    sequence.checked_add(1).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::LocalDate;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026: LocalDate = LocalDate {
        year: 2026,
        month: 11,
        day: 29,
    };
    const SIZE_OK: [u8; 5] = [0x00, 0x10, 0x00, 0x00, 0x00];
    const RECORD_HEADER: [u8; 14] = [
        0x00, 0x01, 0x01, 0x00, 0x00, 0x03, 0x00, 0x28, 0x00, 0x2E, 0x00, 0x00, 0x00, 0x00,
    ];
    const MORE_DAYS_PENDING: [u8; 14] = [
        0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    ];
    const NO_MORE_DAYS: [u8; 14] = [
        0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    const SPO2_RECORD: [u8; 17] = [
        0xEA, 0x07, 0x0B, 0x1D, 0x68, 0x01, 0x00, 0x00, 0x01, 0x04, 0x00, 0x00, 0x00, 0x00, 0x60,
        0x1E, 0x61,
    ];

    fn reply(command: u16, sequence: u16, payload: &[u8]) -> LongFrame {
        LongFrame {
            command,
            sequence,
            payload: payload.to_vec(),
        }
    }

    /// An SpO2 record reply of two items from `start_offset`, today's when `is_today` is 1.
    fn spo2_reply(sequence: u16, is_today: u8, start_offset: u8) -> LongFrame {
        let header = [
            0x00,
            0x01,
            is_today,
            start_offset,
            0x00,
            0x02,
            0x00,
            0x0D,
            0x00,
            0x11,
            0x00,
            0x00,
            0x00,
            0x00,
        ];
        reply(0x0004, sequence, &[&header[..], &SPO2_RECORD].concat())
    }

    fn no_offsets() -> ResumeOffsets {
        ResumeOffsets::for_today(None, NOVEMBER_29_2026)
    }

    fn saved(data_type: HealthDataType, offset: u16) -> ResumeOffsets {
        let mut resume = no_offsets();
        resume.keep(&HealthRecord {
            data_type,
            start_offset: offset,
            item_count: 0,
            bytes: Vec::new(),
        });
        resume
    }

    fn sized_sync(earlier_days: u8, resume: &mut ResumeOffsets) -> HealthSync {
        let mut sync = HealthSync::new(INDIA, EarlierDays::new(earlier_days));
        let _ = sync.take(&reply(0x0005, 2, &SIZE_OK), resume);
        sync
    }

    fn closing_sync(earlier_days: u8, resume: &mut ResumeOffsets) -> HealthSync {
        let mut sync = sized_sync(earlier_days, resume);
        let _ = sync.take(&reply(0x0004, 3, &RECORD_HEADER), resume);
        sync
    }

    fn start_after_stop(stop_reply: &[u8], resume: &mut ResumeOffsets) -> Option<Vec<u8>> {
        let mut sync = closing_sync(1, resume);
        let _ = sync.take(&reply(0x0004, 4, stop_reply), resume);
        sync.request(resume).map(|request| request.payload)
    }

    fn error_of<T>(result: Result<T, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    #[test]
    fn ignores_a_reply_with_another_sequence() {
        let mut sync = HealthSync::new(INDIA, EarlierDays::new(1));

        assert_eq!(
            sync.take(&reply(0x0005, 3, &SIZE_OK), &mut no_offsets())
                .ok(),
            Some(None)
        );
    }

    #[test]
    fn surfaces_a_failed_size_reply() {
        let mut sync = HealthSync::new(INDIA, EarlierDays::new(1));
        let size_failed = reply(0x0005, 2, &[0x00, 0x10, 0x00, 0x00, 0x03]);

        assert_eq!(
            error_of(sync.take(&size_failed, &mut no_offsets())),
            Some(Error::HealthSizeFailed { error_code: 3 })
        );
    }

    #[test]
    fn clears_the_saved_offsets_when_the_watch_cannot_size_its_data() {
        let mut resume = saved(HealthDataType::Spo2, 300);
        let mut sync = HealthSync::new(INDIA, EarlierDays::new(1));
        let _ = sync.take(
            &reply(0x0005, 2, &[0x00, 0x10, 0x00, 0x00, 0x03]),
            &mut resume,
        );

        assert_eq!(resume.item_offset(HealthDataType::Spo2), None);
    }

    #[test]
    fn starts_todays_spo2_from_its_saved_offset() {
        let mut resume = saved(HealthDataType::Spo2, 300);
        let sync = sized_sync(1, &mut resume);

        assert_eq!(
            sync.request(&resume).map(|request| request.payload),
            Some(vec![0x00, 0x01, 0x01, 0x2C, 0x01])
        );
    }

    #[test]
    fn starts_an_earlier_day_from_the_first_item() {
        let mut resume = saved(HealthDataType::Spo2, 300);

        assert_eq!(
            start_after_stop(&MORE_DAYS_PENDING, &mut resume),
            Some(vec![0x00, 0x01, 0x00, 0x00, 0x00])
        );
    }

    #[test]
    fn starts_todays_stress_from_its_saved_offset() {
        let mut resume = saved(HealthDataType::Stress, 300);

        assert_eq!(
            start_after_stop(&NO_MORE_DAYS, &mut resume),
            Some(vec![0x00, 0x02, 0x01, 0x2C, 0x01])
        );
    }

    #[test]
    fn starts_sleep_from_the_first_item_as_it_comes_by_count() {
        let mut resume = saved(HealthDataType::Sleep, 9);
        let mut sync = closing_sync(1, &mut resume);
        let _ = sync.take(&reply(0x0004, 4, &NO_MORE_DAYS), &mut resume);
        let _ = sync.take(&reply(0x0004, 5, &RECORD_HEADER), &mut resume);
        let _ = sync.take(&reply(0x0004, 6, &NO_MORE_DAYS), &mut resume);

        assert_eq!(
            sync.request(&resume).map(|request| request.payload),
            Some(vec![0x00, 0x07, 0x01, 0x00, 0x00])
        );
    }

    #[test]
    fn saves_where_todays_record_ends() {
        let mut resume = no_offsets();
        let mut sync = sized_sync(1, &mut resume);
        let _ = sync.take(&spo2_reply(3, 1, 3), &mut resume);

        assert_eq!(resume.item_offset(HealthDataType::Spo2), Some(5));
    }

    #[test]
    fn keeps_the_saved_offset_after_a_record_without_bytes() {
        let mut resume = saved(HealthDataType::Spo2, 300);
        let _ = closing_sync(1, &mut resume);

        assert_eq!(resume.item_offset(HealthDataType::Spo2), Some(300));
    }

    #[test]
    fn saves_no_offset_from_an_earlier_day() {
        let mut resume = saved(HealthDataType::Spo2, 300);
        let mut sync = closing_sync(1, &mut resume);
        let _ = sync.take(&reply(0x0004, 4, &MORE_DAYS_PENDING), &mut resume);
        let _ = sync.take(&spo2_reply(5, 0, 0), &mut resume);

        assert_eq!(resume.item_offset(HealthDataType::Spo2), Some(300));
    }

    #[test]
    fn reads_a_record_without_bytes_as_a_day_without_readings() {
        let mut resume = no_offsets();
        let mut sync = sized_sync(1, &mut resume);

        assert_eq!(
            sync.take(&reply(0x0004, 3, &RECORD_HEADER), &mut resume)
                .ok(),
            Some(Some(Vec::new()))
        );
    }

    #[test]
    fn rejects_a_stop_reply_to_the_start() {
        let mut resume = no_offsets();
        let mut sync = sized_sync(1, &mut resume);

        assert_eq!(
            error_of(sync.take(&reply(0x0004, 3, &NO_MORE_DAYS), &mut resume)),
            Some(Error::HealthReplyOutOfStep)
        );
    }

    #[test]
    fn rejects_a_record_reply_to_the_stop() {
        let mut resume = no_offsets();
        let mut sync = closing_sync(1, &mut resume);

        assert_eq!(
            error_of(sync.take(&reply(0x0004, 4, &RECORD_HEADER), &mut resume)),
            Some(Error::HealthReplyOutOfStep)
        );
    }

    #[test]
    fn moves_to_the_next_type_after_the_earlier_days_asked_for_though_more_are_pending() {
        let mut resume = no_offsets();
        let mut sync = closing_sync(0, &mut resume);
        let _ = sync.take(&reply(0x0004, 4, &MORE_DAYS_PENDING), &mut resume);

        assert_eq!(
            sync.request(&resume).map(|request| request.payload),
            Some(vec![0x00, 0x02, 0x01, 0x00, 0x00])
        );
    }

    #[test]
    fn follows_the_vendor_order_and_ends_after_heart_rate() {
        let order: Vec<u8> = std::iter::successors(Some(SYNC_ORDER[0]), |synced| synced.next())
            .map(|synced| synced.data_type().code())
            .collect();

        assert_eq!(order, vec![1, 2, 7, 8, 10, 12, 14, 16, 3]);
    }

    #[test]
    fn reads_no_readings_from_a_daily_layout_mapped_only_by_name() {
        let record = HealthRecord {
            data_type: HealthDataType::DailyActivity,
            start_offset: 0,
            item_count: 0,
            bytes: vec![0x10; 36],
        };

        assert_eq!(
            daily_activity_samples(&record, INDIA).ok(),
            Some(Vec::new())
        );
    }

    #[test]
    fn counts_the_sequence_past_u16_max_to_1() {
        assert_eq!(next_sequence(u16::MAX), 1);
    }
}
