use std::collections::VecDeque;
use std::iter::{once, repeat_n};

use super::link::{Outgoing, Reply};
use super::{
    DataRange, FeatureCode, FunctionTable, HealthDay, HealthDayCounts, ShortFrame, SyncCounts,
    VitalsType, decode_health_day_counts, decode_heart_rate_day, decode_sleep_night,
    decode_spo2_block, decode_steps_day, decode_stress_block, decode_sync_counts, ends_health_day,
    health_day_acknowledgement, health_day_request, health_sync_start_request, sync_counts_request,
    vitals_acknowledgement, vitals_request,
};
use crate::long_frame::LongFrame;
use crate::readings::Sample;
use crate::session::SessionError;
use crate::time::UtcOffset;

/// The vendor's numbering is not documented; a reply echoes its request's sequence, so the sync counts from 1.
const FIRST_SEQUENCE: u16 = 1;
const NO_RECORDS: u16 = 0;

/// Stored days before today the sync reads per type, at most what the watch reports; each SpO2 or stress history
/// block counts as one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryDays(u8);

impl HistoryDays {
    pub const fn new(days: u8) -> Self {
        HistoryDays(days)
    }

    fn of(self, stored_days: u8) -> usize {
        usize::from(stored_days.min(self.0))
    }
}

/// Whether the function table lists the stress sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StressSupport {
    Supported,
    Unsupported,
}

impl StressSupport {
    pub(super) fn of(table: &FunctionTable) -> Self {
        if table.supports(FeatureCode::STRESS_SYNC) || table.supports(FeatureCode::STRESS_SYNC_V2) {
            StressSupport::Supported
        } else {
            StressSupport::Unsupported
        }
    }
}

/// The vendor's health sync, limited to heart rate, steps, sleep, SpO2 and stress, the records whose readings have
/// documented units.
pub(super) struct HealthSync {
    offset: UtcOffset,
    history_days: HistoryDays,
    stress: StressSupport,
    stage: Stage,
    tasks: VecDeque<Task>,
    sequence: u16,
}

/// What the sync waits for after writing the current stage's request.
enum Stage {
    Starting,
    Counting(HealthDayCounts),
    ReadingDay {
        query: DayQuery,
        packets: Vec<Vec<u8>>,
    },
    AcknowledgingDay(DayQuery),
    ReadingVitals {
        kind: VitalsType,
        range: DataRange,
    },
    AcknowledgingVitals {
        kind: VitalsType,
        range: DataRange,
        ends_history: bool,
    },
    Done,
}

#[derive(Clone, Copy)]
enum Task {
    Day(DayQuery),
    Vitals(VitalsType, DataRange),
}

/// A day request and how to read the packets that answer it.
#[derive(Clone, Copy)]
struct DayQuery {
    day: HealthDay,
    read: fn(&[Vec<u8>], UtcOffset) -> DaySamples,
}

const TODAY_HEART_RATE: DayQuery = DayQuery {
    day: HealthDay::TodayHeartRate,
    read: heart_rate_samples,
};
const HISTORY_HEART_RATE: DayQuery = DayQuery {
    day: HealthDay::HistoryHeartRate,
    read: heart_rate_samples,
};
const TODAY_STEPS: DayQuery = DayQuery {
    day: HealthDay::TodaySteps,
    read: step_samples,
};
const TODAY_SLEEP: DayQuery = DayQuery {
    day: HealthDay::TodaySleep,
    read: sleep_samples,
};
const HISTORY_STEPS: DayQuery = DayQuery {
    day: HealthDay::HistorySteps,
    read: step_samples,
};
const HISTORY_SLEEP: DayQuery = DayQuery {
    day: HealthDay::HistorySleep,
    read: sleep_samples,
};

type Taken = Result<(Stage, Option<Vec<Sample>>), SessionError>;
type DaySamples = Result<Vec<Sample>, SessionError>;

impl HealthSync {
    pub(super) fn new(offset: UtcOffset, history_days: HistoryDays, stress: StressSupport) -> Self {
        HealthSync {
            offset,
            history_days,
            stress,
            stage: Stage::Starting,
            tasks: VecDeque::new(),
            sequence: FIRST_SEQUENCE,
        }
    }

    /// The request of the current stage, none once the sync is done.
    pub(super) fn outgoing(&self) -> Option<Outgoing> {
        let short = |frame| Some(Outgoing::Short(frame));
        match &self.stage {
            Stage::Starting => short(health_sync_start_request()),
            Stage::Counting(_) => short(sync_counts_request()),
            Stage::ReadingDay { query, .. } => short(health_day_request(query.day)),
            Stage::AcknowledgingDay(query) => short(health_day_acknowledgement(query.day)),
            Stage::ReadingVitals { kind, range } => {
                Some(Outgoing::Long(self.vitals_request(*kind, *range)))
            }
            Stage::AcknowledgingVitals { kind, range, .. } => {
                Some(Outgoing::Long(self.vitals_acknowledgement(*kind, *range)))
            }
            Stage::Done => None,
        }
    }

    /// The samples of a reply that completes the current stage, or `None` for any other frame.
    pub(super) fn take(&mut self, reply: &Reply) -> Result<Option<Vec<Sample>>, SessionError> {
        let stage = std::mem::replace(&mut self.stage, Stage::Done);
        let (stage, samples) = match reply {
            Reply::Short(frame) => self.take_short(stage, frame)?,
            Reply::Long(frame) => self.take_long(stage, frame)?,
        };
        self.stage = stage;
        Ok(samples)
    }

    fn take_short(&mut self, stage: Stage, frame: &ShortFrame) -> Taken {
        match stage {
            Stage::Starting if frame.answers(&health_sync_start_request()) => {
                let days = decode_health_day_counts(&frame.payload)?;
                Ok((Stage::Counting(days), Some(Vec::new())))
            }
            Stage::Counting(days) if frame.answers(&sync_counts_request()) => {
                let counts = decode_sync_counts(&frame.payload)?;
                self.tasks = self.plan(days, counts);
                Ok((self.next_stage(), Some(Vec::new())))
            }
            Stage::ReadingDay { query, packets } if ends_health_day(frame) => {
                let samples = query.samples(&packets, self.offset)?;
                Ok((Stage::AcknowledgingDay(query), Some(samples)))
            }
            Stage::ReadingDay { query, mut packets }
                if frame.answers(&health_day_request(query.day)) =>
            {
                packets.push(frame.payload.clone());
                Ok((Stage::ReadingDay { query, packets }, None))
            }
            Stage::AcknowledgingDay(query)
                if frame.answers(&health_day_acknowledgement(query.day)) =>
            {
                Ok((self.next_stage(), Some(Vec::new())))
            }
            stage => Ok((stage, None)),
        }
    }

    fn take_long(&mut self, stage: Stage, frame: &LongFrame) -> Taken {
        match stage {
            Stage::ReadingVitals { kind, range }
                if answers(&self.vitals_request(kind, range), frame) =>
            {
                let (has_more, samples) = read_vitals_block(kind, &frame.payload, self.offset)?;
                let ends_history = range == DataRange::History && !has_more;
                self.sequence += 1;
                let stage = Stage::AcknowledgingVitals {
                    kind,
                    range,
                    ends_history,
                };
                Ok((stage, Some(samples)))
            }
            Stage::AcknowledgingVitals {
                kind,
                range,
                ends_history,
            } if answers(&self.vitals_acknowledgement(kind, range), frame) => {
                self.sequence += 1;
                if ends_history {
                    self.tasks.retain(|task| {
                        !matches!(task, Task::Vitals(next, DataRange::History) if *next == kind)
                    });
                }
                Ok((self.next_stage(), Some(Vec::new())))
            }
            stage => Ok((stage, None)),
        }
    }

    /// Today first, then the stored days, then SpO2 and stress.
    fn plan(&self, days: HealthDayCounts, counts: SyncCounts) -> VecDeque<Task> {
        [TODAY_HEART_RATE, TODAY_STEPS, TODAY_SLEEP]
            .into_iter()
            .chain(repeat_n(
                HISTORY_HEART_RATE,
                self.history_days.of(days.heart_rate_days),
            ))
            .chain(repeat_n(
                HISTORY_STEPS,
                self.history_days.of(days.step_days),
            ))
            .chain(repeat_n(
                HISTORY_SLEEP,
                self.history_days.of(days.sleep_days),
            ))
            .map(Task::Day)
            .chain(self.vitals_tasks(VitalsType::Spo2, counts.spo2))
            .chain(self.stress_tasks(counts.stress))
            .collect()
    }

    /// Only when the watch holds stress records and lists the stress sync.
    fn stress_tasks(&self, records: u16) -> Vec<Task> {
        match self.stress {
            StressSupport::Supported => self.vitals_tasks(VitalsType::Stress, records),
            StressSupport::Unsupported => Vec::new(),
        }
    }

    /// Only when the watch holds records: today, then history blocks while the watch reports more.
    fn vitals_tasks(&self, kind: VitalsType, records: u16) -> Vec<Task> {
        if records == NO_RECORDS {
            return Vec::new();
        }
        once(DataRange::Today)
            .chain(repeat_n(
                DataRange::History,
                usize::from(self.history_days.0),
            ))
            .map(|range| Task::Vitals(kind, range))
            .collect()
    }

    fn next_stage(&mut self) -> Stage {
        match self.tasks.pop_front() {
            Some(Task::Day(query)) => Stage::ReadingDay {
                query,
                packets: Vec::new(),
            },
            Some(Task::Vitals(kind, range)) => Stage::ReadingVitals { kind, range },
            None => Stage::Done,
        }
    }

    fn vitals_request(&self, kind: VitalsType, range: DataRange) -> LongFrame {
        vitals_request(kind, range, self.sequence)
    }

    fn vitals_acknowledgement(&self, kind: VitalsType, range: DataRange) -> LongFrame {
        vitals_acknowledgement(kind, range, self.sequence)
    }
}

impl DayQuery {
    /// A day the watch ends without any packet holds no samples.
    fn samples(&self, packets: &[Vec<u8>], offset: UtcOffset) -> DaySamples {
        if packets.is_empty() {
            return Ok(Vec::new());
        }
        (self.read)(packets, offset)
    }
}

fn heart_rate_samples(packets: &[Vec<u8>], offset: UtcOffset) -> DaySamples {
    Ok(decode_heart_rate_day(packets)?.samples(offset)?)
}

fn step_samples(packets: &[Vec<u8>], offset: UtcOffset) -> DaySamples {
    Ok(decode_steps_day(packets)?.samples(offset)?)
}

fn sleep_samples(packets: &[Vec<u8>], offset: UtcOffset) -> DaySamples {
    Ok(decode_sleep_night(packets)?.samples(offset)?)
}

/// Whether the watch has more history blocks, and the samples of this one.
fn read_vitals_block(
    kind: VitalsType,
    payload: &[u8],
    offset: UtcOffset,
) -> Result<(bool, Vec<Sample>), SessionError> {
    match kind {
        VitalsType::Spo2 => {
            let block = decode_spo2_block(payload)?;
            Ok((block.has_more, block.samples(offset)?))
        }
        VitalsType::Stress => {
            let block = decode_stress_block(payload)?;
            Ok((block.has_more, block.samples(offset)?))
        }
    }
}

/// A reply carries the command and sequence of its request.
fn answers(request: &LongFrame, reply: &LongFrame) -> bool {
    (reply.command, reply.sequence) == (request.command, request.sequence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touchgui::decode_short_frame;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const DAY_COUNTS: [u8; 8] = [0x08, 0x01, 0x00, 0x00, 0x01, 0x03, 0x07, 0x00];
    const NO_SPO2_COUNTS: [u8; 20] = [
        0x02, 0xF3, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    const TODAY_SLEEP_PACKETS: [[u8; 20]; 3] = [
        [
            0x08, 0x04, 0x01, 0x0A, 0xEA, 0x07, 0x0B, 0x1D, 0x06, 0x1E, 0x3C, 0x00, 0x02, 0x03,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ],
        [
            0x08, 0x04, 0x02, 0x0B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ],
        [
            0x08, 0x04, 0x03, 0x04, 0x02, 0x28, 0x03, 0x14, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ],
    ];
    const DAY_END: [u8; 2] = [0x08, 0xEE];

    fn short(notification: &[u8]) -> Reply {
        Reply::Short(decode_short_frame(notification).expect("fixtures are frames"))
    }

    fn answer(sync: &mut HealthSync, notifications: &[&[u8]]) {
        for notification in notifications {
            let _ = sync.take(&short(notification));
        }
    }

    fn counted_sync(history_days: u8, sync_counts: &[u8]) -> HealthSync {
        let mut sync = HealthSync::new(
            INDIA,
            HistoryDays::new(history_days),
            StressSupport::Unsupported,
        );
        answer(&mut sync, &[&DAY_COUNTS, sync_counts]);
        sync
    }

    fn reading_today_sleep() -> HealthSync {
        let mut sync = counted_sync(0, &NO_SPO2_COUNTS);
        answer(
            &mut sync,
            &[&DAY_END, &[0x08, 0x07], &DAY_END, &[0x08, 0x03]],
        );
        sync
    }

    fn planned(sync: &HealthSync) -> Vec<(u8, u8)> {
        sync.tasks
            .iter()
            .map(|task| match task {
                Task::Day(query) => (0x08, query.day as u8),
                Task::Vitals(kind, range) => (*kind as u8, *range as u8),
            })
            .collect()
    }

    fn short_request(sync: &HealthSync) -> Option<Vec<u8>> {
        match sync.outgoing() {
            Some(Outgoing::Short(frame)) => Some(frame),
            _ => None,
        }
    }

    fn long_request(sync: &HealthSync) -> Option<LongFrame> {
        match sync.outgoing() {
            Some(Outgoing::Long(frame)) => Some(frame),
            _ => None,
        }
    }

    fn spo2_reply(sequence: u16, has_more: u8) -> Reply {
        let mut payload = vec![
            0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x1B, 0x00, 0x06, 0x00, 0x00, 0x00, has_more,
            0xEA, 0x07, 0x0B, 0x1C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        payload.extend([0xF0, 0x5C, 0x0B, 0x6B, 0x60, 0x3C]);
        Reply::Long(LongFrame {
            command: 0x0004,
            sequence,
            payload,
        })
    }

    fn acknowledged(sequence: u16) -> Reply {
        Reply::Long(LongFrame {
            command: 0x0004,
            sequence,
            payload: vec![0x01, 0x01, 0x00],
        })
    }

    #[test]
    fn asks_the_data_counts_after_the_stored_days() {
        let mut sync = HealthSync::new(INDIA, HistoryDays::new(1), StressSupport::Unsupported);
        answer(&mut sync, &[&DAY_COUNTS]);

        assert_eq!(short_request(&sync), Some(vec![0x02, 0xF3]));
    }

    #[test]
    fn plans_heart_rate_steps_and_sleep_then_spo2_with_history_capped_at_the_config() {
        let mut spo2_counts = NO_SPO2_COUNTS;
        spo2_counts[10] = 0x02;
        let sync = counted_sync(2, &spo2_counts);

        assert_eq!(
            planned(&sync),
            vec![
                (0x08, 0x03),
                (0x08, 0x04),
                (0x08, 0x08),
                (0x08, 0x08),
                (0x08, 0x05),
                (0x08, 0x06),
                (0x08, 0x06),
                (1, 1),
                (1, 0),
                (1, 0)
            ]
        );
    }

    fn planned_with_stress(support: StressSupport) -> Vec<(u8, u8)> {
        let mut counts = NO_SPO2_COUNTS;
        counts[14] = 0x03;
        let mut sync = HealthSync::new(INDIA, HistoryDays::new(1), support);
        answer(&mut sync, &[&DAY_COUNTS, &counts]);
        planned(&sync)
    }

    #[test]
    fn plans_stress_today_then_history_when_the_watch_lists_it_and_holds_records() {
        assert_eq!(
            planned_with_stress(StressSupport::Supported)[5..],
            [(16, 1), (16, 0)]
        );
    }

    #[test]
    fn leaves_out_stress_when_the_watch_does_not_list_the_stress_sync() {
        assert!(
            planned_with_stress(StressSupport::Unsupported)
                .iter()
                .all(|&(kind, _)| kind != 16)
        );
    }

    #[test]
    fn leaves_out_stress_when_the_watch_holds_no_stress_records() {
        let mut sync = HealthSync::new(INDIA, HistoryDays::new(1), StressSupport::Supported);
        answer(&mut sync, &[&DAY_COUNTS, &NO_SPO2_COUNTS]);

        assert!(planned(&sync).iter().all(|&(kind, _)| kind != 16));
    }

    #[test]
    fn asks_todays_heart_rate_before_todays_steps() {
        let sync = counted_sync(0, &NO_SPO2_COUNTS);

        assert_eq!(short_request(&sync), Some(vec![0x08, 0x07, 0x01]));
    }

    #[test]
    fn leaves_out_spo2_when_the_watch_holds_none() {
        let sync = counted_sync(0, &NO_SPO2_COUNTS);

        assert_eq!(planned(&sync), vec![(0x08, 0x03), (0x08, 0x04)]);
    }

    #[test]
    fn has_no_samples_for_a_day_ended_without_packets() {
        let mut sync = reading_today_sleep();

        assert_eq!(sync.take(&short(&DAY_END)).ok(), Some(Some(Vec::new())));
    }

    #[test]
    fn fails_on_a_day_without_its_summary_packet() {
        let mut sync = reading_today_sleep();
        answer(
            &mut sync,
            &[&TODAY_SLEEP_PACKETS[0], &TODAY_SLEEP_PACKETS[2]],
        );

        assert!(sync.take(&short(&DAY_END)).is_err());
    }

    #[test]
    fn waits_for_the_echo_of_the_acknowledgement() {
        let mut sync = reading_today_sleep();
        answer(&mut sync, &[&DAY_END, &DAY_END, &[0x08, 0x03]]);

        assert_eq!(short_request(&sync), Some(vec![0x08, 0x04, 0x02]));
    }

    #[test]
    fn ignores_a_long_frame_of_another_sequence() {
        let mut sync = HealthSync::new(INDIA, HistoryDays::new(1), StressSupport::Unsupported);
        sync.stage = Stage::ReadingVitals {
            kind: VitalsType::Spo2,
            range: DataRange::History,
        };

        assert_eq!(sync.take(&spo2_reply(2, 0)).ok(), Some(None));
    }

    #[test]
    fn stops_the_spo2_history_at_a_block_without_more() {
        let mut sync = HealthSync::new(INDIA, HistoryDays::new(3), StressSupport::Unsupported);
        sync.stage = Stage::ReadingVitals {
            kind: VitalsType::Spo2,
            range: DataRange::History,
        };
        sync.tasks = VecDeque::from([
            Task::Vitals(VitalsType::Spo2, DataRange::History),
            Task::Vitals(VitalsType::Spo2, DataRange::History),
        ]);
        let _ = sync.take(&spo2_reply(1, 0));
        let _ = sync.take(&acknowledged(2));

        assert!(sync.outgoing().is_none());
    }

    #[test]
    fn asks_the_next_spo2_history_block_while_the_watch_has_more() {
        let mut sync = HealthSync::new(INDIA, HistoryDays::new(3), StressSupport::Unsupported);
        sync.stage = Stage::ReadingVitals {
            kind: VitalsType::Spo2,
            range: DataRange::History,
        };
        sync.tasks = VecDeque::from([Task::Vitals(VitalsType::Spo2, DataRange::History)]);
        let _ = sync.take(&spo2_reply(1, 1));
        let _ = sync.take(&acknowledged(2));

        assert_eq!(
            long_request(&sync),
            Some(vitals_request(VitalsType::Spo2, DataRange::History, 3))
        );
    }
}
