use std::collections::VecDeque;

use super::Error;
use super::fitness_id::{
    DataType, FitnessId, confirm_records_command, decode_ids_reply, history_ids_command,
    request_records_command, today_ids_command,
};
use super::sport_record::{RecordAssembler, WorkoutReport, has_report_layout};
use super::wear_link::{Heard, WearChannel, WearLink};
use crate::readings::Sample;
use crate::session::{Characteristic, Request};

/// Which stored workouts a pass takes: the earlier days', then today's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    History,
    Today,
}

/// The records of one workout, which share a start time.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Workout {
    ids: Vec<FitnessId>,
}

enum Stage {
    AwaitingIds,
    Fetching(Workout),
    Confirming,
}

/// What a notification on the protobuf service moved the workout sync to.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Taken {
    pub(super) requests: Vec<Request>,
    pub(super) samples: Vec<Sample>,
    pub(super) finished: bool,
}

/// The workout sync: list the stored workouts, take each report, then let the watch drop what was read.
pub(super) struct WorkoutSync {
    link: WearLink,
    pass: Pass,
    stage: Stage,
    waiting: VecDeque<Workout>,
    converted: VecDeque<Workout>,
    records: RecordAssembler,
}

type Step = Result<Taken, Error>;

impl WorkoutSync {
    /// Asks for the earlier days' workouts.
    pub(super) fn start(channel: WearChannel) -> Result<(Self, Taken), Error> {
        let mut sync = WorkoutSync {
            link: WearLink::new(channel),
            pass: Pass::History,
            stage: Stage::AwaitingIds,
            waiting: VecDeque::new(),
            converted: VecDeque::new(),
            records: RecordAssembler::default(),
        };
        let first = sync.ask_for_ids()?;
        Ok((sync, first))
    }

    pub(super) fn hears(&self, characteristic: Characteristic) -> bool {
        self.link.hears(characteristic)
    }

    pub(super) fn take(&mut self, characteristic: Characteristic, bytes: &[u8]) -> Step {
        let mut heard = self.link.hear(characteristic, bytes);
        let acknowledgements = std::mem::take(&mut heard.requests);
        let mut taken = self.advance(heard)?;
        taken.requests.splice(0..0, acknowledgements);
        Ok(taken)
    }

    fn advance(&mut self, heard: Heard) -> Step {
        if let Some(reply) = heard.reply {
            return self.take_reply(&reply);
        }
        if let Some(transfer) = heard.record {
            return self.take_record(&transfer);
        }
        if heard.command_accepted {
            return self.take_acceptance();
        }
        Ok(Taken::default())
    }

    fn take_reply(&mut self, reply: &[u8]) -> Step {
        let Stage::AwaitingIds = self.stage else {
            return Ok(Taken::default());
        };
        let Some(ids) = decode_ids_reply(reply)? else {
            return Ok(Taken::default());
        };
        self.waiting = workouts_to_take(&ids);
        self.fetch_next()
    }

    fn take_record(&mut self, transfer: &[u8]) -> Step {
        let Stage::Fetching(workout) = &self.stage else {
            return Ok(Taken::default());
        };
        let Some(record) = self.records.push(transfer)? else {
            return Ok(Taken::default());
        };
        let Some(report) = WorkoutReport::decode(&record)? else {
            return Ok(Taken::default());
        };
        self.converted.push_back(workout.clone());
        let mut taken = self.fetch_next()?;
        taken.samples = report.samples();
        Ok(taken)
    }

    /// The watch has accepted every confirmation once its link is idle again.
    fn take_acceptance(&mut self) -> Step {
        match self.stage {
            Stage::Confirming if self.link.is_idle() => self.finish_pass(),
            Stage::Confirming | Stage::AwaitingIds | Stage::Fetching(_) => Ok(Taken::default()),
        }
    }

    fn fetch_next(&mut self) -> Step {
        let Some(workout) = self.waiting.pop_front() else {
            return self.confirm_converted();
        };
        let requests = self.link.send(&request_records_command(&workout.ids))?;
        self.stage = Stage::Fetching(workout);
        Ok(Taken {
            requests,
            ..Taken::default()
        })
    }

    /// The watch drops only the workouts whose report was read and turned into samples.
    fn confirm_converted(&mut self) -> Step {
        self.stage = Stage::Confirming;
        let mut requests = Vec::new();
        for workout in std::mem::take(&mut self.converted) {
            requests.extend(self.link.send(&confirm_records_command(&workout.ids))?);
        }
        if self.link.is_idle() {
            return self.finish_pass();
        }
        Ok(Taken {
            requests,
            ..Taken::default()
        })
    }

    fn finish_pass(&mut self) -> Step {
        match self.pass {
            Pass::History => {
                self.pass = Pass::Today;
                self.ask_for_ids()
            }
            Pass::Today => Ok(Taken {
                finished: true,
                ..Taken::default()
            }),
        }
    }

    fn ask_for_ids(&mut self) -> Step {
        let command = match self.pass {
            Pass::History => history_ids_command(),
            Pass::Today => today_ids_command(),
        };
        self.stage = Stage::AwaitingIds;
        Ok(Taken {
            requests: self.link.send(&command)?,
            ..Taken::default()
        })
    }
}

/// Workouts are the sport-data ids sharing a start time; only those with a readable report are taken.
fn workouts_to_take(ids: &[FitnessId]) -> VecDeque<Workout> {
    let mut workouts: Vec<Workout> = Vec::new();
    for id in ids.iter().filter(|id| id.is_sport_data()) {
        match workouts
            .iter_mut()
            .find(|workout| workout.ids[0].started_at() == id.started_at())
        {
            Some(workout) => workout.ids.push(*id),
            None => workouts.push(Workout { ids: vec![*id] }),
        }
    }
    workouts.into_iter().filter(has_readable_report).collect()
}

fn has_readable_report(workout: &Workout) -> bool {
    workout
        .ids
        .iter()
        .any(|id| id.data_type() == DataType::Report && has_report_layout(id.sport_type()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Uuid;
    use crate::zh_navplus::wear_link::{PROTOBUF_CONTROL, PROTOBUF_REPLIES, SPORT_RECORDS};

    const SERVICE: Uuid = Uuid(0x1618_6F00_0000_1000_8000_0080_7F9B_34FB);
    const REPLIES: Characteristic = Characteristic {
        service: SERVICE,
        uuid: PROTOBUF_REPLIES,
    };
    const COMMANDS: Characteristic = Characteristic {
        service: SERVICE,
        uuid: PROTOBUF_CONTROL,
    };
    const RECORDS: Characteristic = Characteristic {
        service: SERVICE,
        uuid: SPORT_RECORDS,
    };
    const CHANNEL: WearChannel = WearChannel {
        replies: REPLIES,
        commands: COMMANDS,
        records: RECORDS,
    };
    const WATCH_READY: [u8; 6] = [0x00, 0x00, 0x01, 0x01, 0x00, 0x00];
    const WATCH_CONFIRM: [u8; 6] = [0x00, 0x00, 0x01, 0x00, 0x00, 0x00];
    const ONE_PACKET_HEADER: [u8; 6] = [0x00, 0x00, 0x00, 0x00, 0x01, 0x00];
    const EMPTY_ID_LIST: [u8; 6] = [0x08, 0x08, 0x10, 0x02, 0x52, 0x00];
    const RUN_REPORT_ID: [u8; 7] = [0x00, 0x5E, 0xF9, 0x6A, 0x16, 0x00, 0x85];
    const RUN_POINTS_ID: [u8; 7] = [0x00, 0x5E, 0xF9, 0x6A, 0x16, 0x00, 0x84];
    const OTHER_DAY_REPORT_ID: [u8; 7] = [0x80, 0x79, 0xFA, 0x6A, 0x16, 0x00, 0x85];
    const SWIMMING_REPORT_ID: [u8; 7] = [0xE0, 0xF2, 0xF8, 0x6A, 0x16, 0x60, 0xA1];
    const NOT_SPORT_DATA_ID: [u8; 7] = [0x40, 0x6C, 0xF7, 0x6A, 0x16, 0x00, 0x05];
    const POINTS_ONLY_ID: [u8; 7] = [0x00, 0x00, 0xF0, 0x6A, 0x16, 0x00, 0x84];

    fn ids(raw: &[[u8; 7]]) -> Vec<FitnessId> {
        raw.iter().copied().map(FitnessId::from_bytes).collect()
    }

    fn started() -> WorkoutSync {
        WorkoutSync::start(CHANNEL).map(|(sync, _)| sync).unwrap()
    }

    fn accepted_history_command(sync: &mut WorkoutSync) {
        let _ = sync.take(COMMANDS, &WATCH_READY);
        let _ = sync.take(COMMANDS, &WATCH_CONFIRM);
    }

    fn deliver_reply(sync: &mut WorkoutSync, packet: &[u8]) -> Step {
        let _ = sync.take(REPLIES, &ONE_PACKET_HEADER);
        sync.take(REPLIES, &[&[0x01, 0x00], packet].concat())
    }

    #[test]
    fn asks_for_the_history_first() {
        assert_eq!(
            WorkoutSync::start(CHANNEL).map(|(_, taken)| taken.requests),
            Ok(vec![Request::Write {
                characteristic: COMMANDS,
                value: ONE_PACKET_HEADER.to_vec(),
                with_response: true
            }])
        );
    }

    #[test]
    fn groups_sport_data_ids_by_start_time() {
        let workouts = workouts_to_take(&ids(&[RUN_POINTS_ID, OTHER_DAY_REPORT_ID, RUN_REPORT_ID]));

        assert_eq!(
            workouts
                .iter()
                .map(|workout| workout.ids.len())
                .collect::<Vec<_>>(),
            vec![2, 1]
        );
    }

    #[test]
    fn leaves_out_ids_of_other_kinds() {
        assert_eq!(
            workouts_to_take(&ids(&[NOT_SPORT_DATA_ID, RUN_REPORT_ID])).len(),
            1
        );
    }

    #[test]
    fn leaves_out_a_workout_whose_sport_type_has_no_report_layout() {
        assert_eq!(
            workouts_to_take(&ids(&[SWIMMING_REPORT_ID])),
            VecDeque::new()
        );
    }

    #[test]
    fn leaves_out_a_workout_the_watch_lists_without_a_report() {
        assert_eq!(workouts_to_take(&ids(&[POINTS_ONLY_ID])), VecDeque::new());
    }

    #[test]
    fn asks_for_todays_workouts_when_the_history_is_empty() {
        let mut sync = started();
        accepted_history_command(&mut sync);

        assert_eq!(
            deliver_reply(&mut sync, &EMPTY_ID_LIST).map(|taken| taken.requests.len()),
            Ok(2)
        );
    }

    #[test]
    fn rejects_an_id_list_that_is_not_whole_ids() {
        let mut sync = started();
        let malformed = [0x08, 0x08, 0x52, 0x04, 0x12, 0x02, 0xAA, 0xBB];

        assert_eq!(
            deliver_reply(&mut sync, &malformed),
            Err(Error::FitnessIdsLength { length: 2 })
        );
    }

    #[test]
    fn ignores_a_record_while_it_waits_for_ids() {
        let mut sync = started();
        let _ = sync.take(RECORDS, &ONE_PACKET_HEADER);

        assert_eq!(
            sync.take(RECORDS, &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0xAA])
                .map(|taken| taken.samples),
            Ok(Vec::new())
        );
    }
}
