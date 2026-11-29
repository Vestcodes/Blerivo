use super::commands::BoundWatch;
use super::frame::Frame;
use super::records::{
    ActivityRecord, History, decode_activity_records, decode_blood_oxygen_records,
    decode_blood_pressure_records, decode_heart_rate_records, decode_temperature_records,
    history_delete_request, history_read_request,
};
use crate::readings::{InstantOutOfRange, Sample};
use crate::session::SessionError;
use crate::time::UtcOffset;

/// boAt's order without sleep, whose stages the vendor re-scores from movement on some watches.
const SYNCED_HISTORIES: [SyncedHistory; 5] = [
    SyncedHistory::Activity,
    SyncedHistory::HeartRate,
    SyncedHistory::BloodPressure,
    SyncedHistory::Temperature,
    SyncedHistory::BloodOxygen,
];
const FINAL_BATCH_MOST_RECORDS: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncedHistory {
    Activity,
    HeartRate,
    BloodPressure,
    Temperature,
    BloodOxygen,
}

impl SyncedHistory {
    fn history(self) -> History {
        match self {
            SyncedHistory::Activity => History::Activity,
            SyncedHistory::HeartRate => History::HeartRate,
            SyncedHistory::BloodPressure => History::BloodPressure,
            SyncedHistory::Temperature => History::Temperature,
            SyncedHistory::BloodOxygen => History::BloodOxygen,
        }
    }
}

/// Reads each history the watch lists, deletes every batch read, and reads again while a batch held several records.
pub(super) struct HistorySync {
    remaining: std::vec::IntoIter<SyncedHistory>,
    fetch: Fetch,
    offset: UtcOffset,
    last_activity: Option<ActivityRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fetch {
    Reading(SyncedHistory),
    Deleting {
        history: SyncedHistory,
        read_again: bool,
    },
    Done,
}

struct Batch {
    records: usize,
    samples: Vec<Sample>,
}

impl HistorySync {
    pub(super) fn new(
        watch: &BoundWatch,
        offset: UtcOffset,
        last_activity: Option<ActivityRecord>,
    ) -> Self {
        let listed: Vec<SyncedHistory> = SYNCED_HISTORIES
            .into_iter()
            .filter(|synced| watch.data_keys.contains(&synced.history().data_key()))
            .collect();
        let mut sync = HistorySync {
            remaining: listed.into_iter(),
            fetch: Fetch::Done,
            offset,
            last_activity,
        };
        sync.fetch = sync.next_history();
        sync
    }

    /// The request whose reply the sync waits for, or `None` once every history is read.
    pub(super) fn request(&self) -> Option<Vec<u8>> {
        match self.fetch {
            Fetch::Reading(history) => Some(history_read_request(history.history())),
            Fetch::Deleting { history, .. } => Some(history_delete_request(history.history())),
            Fetch::Done => None,
        }
    }

    pub(super) fn last_activity(&self) -> Option<ActivityRecord> {
        self.last_activity
    }

    /// The samples of the reply to the current request; the vendor drops a NACK read, so the sync keeps waiting.
    pub(super) fn take(&mut self, reply: &Frame) -> Result<Option<Vec<Sample>>, SessionError> {
        match self.fetch {
            Fetch::Reading(_) if reply.is_nack => Ok(None),
            Fetch::Reading(history) => {
                let batch = self.read(history, &reply.payload)?;
                self.fetch = self.after_reading(history, batch.records);
                Ok(Some(batch.samples))
            }
            Fetch::Deleting {
                history,
                read_again,
            } => {
                self.fetch = self.after_deleting(history, read_again);
                Ok(Some(Vec::new()))
            }
            Fetch::Done => Ok(None),
        }
    }

    fn next_history(&mut self) -> Fetch {
        self.remaining.next().map_or(Fetch::Done, Fetch::Reading)
    }

    fn after_reading(&mut self, history: SyncedHistory, records: usize) -> Fetch {
        match records {
            0 => self.next_history(),
            _ => Fetch::Deleting {
                history,
                read_again: records > FINAL_BATCH_MOST_RECORDS,
            },
        }
    }

    fn after_deleting(&mut self, history: SyncedHistory, read_again: bool) -> Fetch {
        if read_again {
            Fetch::Reading(history)
        } else {
            self.next_history()
        }
    }

    fn read(&mut self, history: SyncedHistory, payload: &[u8]) -> Result<Batch, SessionError> {
        let offset = self.offset;
        match history {
            SyncedHistory::Activity => self.read_activity(payload),
            SyncedHistory::HeartRate => readings(decode_heart_rate_records(payload)?, |record| {
                record.sample(offset).map(Some)
            }),
            SyncedHistory::BloodPressure => {
                readings(decode_blood_pressure_records(payload)?, |record| {
                    record.sample(offset).map(Some)
                })
            }
            SyncedHistory::Temperature => {
                readings(decode_temperature_records(payload)?, |record| {
                    record.sample(offset)
                })
            }
            SyncedHistory::BloodOxygen => {
                readings(decode_blood_oxygen_records(payload)?, |record| {
                    record.sample(offset)
                })
            }
        }
    }

    /// Each daily total counts from the record before it, across batches and from the last session.
    fn read_activity(&mut self, payload: &[u8]) -> Result<Batch, SessionError> {
        let records = decode_activity_records(payload)?;
        let mut samples = Vec::new();
        for record in &records {
            samples.extend(record.steps_since(self.last_activity, self.offset)?);
            self.last_activity = Some(*record);
        }
        Ok(Batch {
            records: records.len(),
            samples,
        })
    }
}

fn readings<R>(
    records: Vec<R>,
    sample: impl Fn(&R) -> Result<Option<Sample>, InstantOutOfRange>,
) -> Result<Batch, SessionError> {
    let samples = records
        .iter()
        .map(sample)
        .filter_map(Result::transpose)
        .collect::<Result<_, _>>()?;
    Ok(Batch {
        records: records.len(),
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::sma::{
        DeviceId, DeviceTime, Error, KeyFlag, SleepAlgorithm, decode_frame, request_frame,
    };
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const ACTIVITY_KEY: u8 = 0x02;
    const HEART_RATE_KEY: u8 = 0x03;
    const SEVEN_AM: [u8; 4] = [0x32, 0x9E, 0x89, 0xF0];
    const EIGHT_AM: [u8; 4] = [0x32, 0x9E, 0x98, 0x00];
    const NINE_AM: [u8; 4] = [0x32, 0x9E, 0xA6, 0x10];
    const NO_CALORIES_OR_DISTANCE: [u8; 8] = [0; 8];

    fn watch(data_keys: Vec<u16>) -> BoundWatch {
        BoundWatch {
            device_id: DeviceId(1),
            data_keys,
            sleep_algorithm: SleepAlgorithm(0),
        }
    }

    fn sync_of(data_keys: Vec<u16>) -> HistorySync {
        HistorySync::new(&watch(data_keys), INDIA, None)
    }

    fn reply(flags: u8, key: u8, key_flag: KeyFlag, payload: &[u8]) -> Frame {
        let mut bytes = request_frame(0x05, key, key_flag, payload).unwrap();
        bytes[1] = flags;
        decode_frame(&bytes).unwrap()
    }

    fn read_reply(key: u8, payload: &[u8]) -> Frame {
        reply(0x11, key, KeyFlag::Read, payload)
    }

    fn delete_reply(key: u8) -> Frame {
        reply(0x11, key, KeyFlag::Delete, &[])
    }

    fn activity(at: [u8; 4], steps: [u8; 3]) -> Vec<u8> {
        [at.as_slice(), &[0x08], &steps, &NO_CALORIES_OR_DISTANCE].concat()
    }

    /// Answers every request with an empty batch and lists the requests made.
    fn requests_until_done(mut sync: HistorySync) -> Vec<Vec<u8>> {
        let mut requests = Vec::new();
        while let Some(request) = sync.request() {
            let _ = sync.take(&read_reply(decode_frame(&request).unwrap().key, &[]));
            requests.push(request);
        }
        requests
    }

    fn samples_of(sync: &mut HistorySync, reply: &Frame) -> Option<Vec<Sample>> {
        sync.take(reply).ok().flatten()
    }

    #[test]
    fn reads_the_listed_histories_in_boat_order_and_skips_sleep() {
        let sync = sync_of(vec![0x0509, 0x0505, 0x0502]);

        assert_eq!(
            requests_until_done(sync),
            vec![
                history_read_request(History::Activity),
                history_read_request(History::BloodOxygen),
            ]
        );
    }

    #[test]
    fn deletes_a_batch_after_reading_it() {
        let mut sync = sync_of(vec![0x0503]);
        let _ = sync.take(&read_reply(
            HEART_RATE_KEY,
            &[0x32, 0x9E, 0x98, 0x00, 72, 0],
        ));

        assert_eq!(
            sync.request(),
            Some(history_delete_request(History::HeartRate))
        );
    }

    #[test]
    fn reads_again_after_deleting_a_batch_of_several_records() {
        let mut sync = sync_of(vec![0x0503, 0x0504]);
        let two_records = [0x32, 0x9E, 0x98, 0x00, 72, 0, 0x32, 0x9E, 0xA6, 0x10, 75, 0];
        let _ = sync.take(&read_reply(HEART_RATE_KEY, &two_records));
        let _ = sync.take(&delete_reply(HEART_RATE_KEY));

        assert_eq!(
            sync.request(),
            Some(history_read_request(History::HeartRate))
        );
    }

    #[test]
    fn moves_on_after_deleting_a_batch_of_one_record() {
        let mut sync = sync_of(vec![0x0503, 0x0504]);
        let _ = sync.take(&read_reply(
            HEART_RATE_KEY,
            &[0x32, 0x9E, 0x98, 0x00, 72, 0],
        ));
        let _ = sync.take(&delete_reply(HEART_RATE_KEY));

        assert_eq!(
            sync.request(),
            Some(history_read_request(History::BloodPressure))
        );
    }

    #[test]
    fn keeps_waiting_after_a_nack_read() {
        let mut sync = sync_of(vec![0x0503]);

        assert_eq!(
            sync.take(&reply(0x31, HEART_RATE_KEY, KeyFlag::Read, &[]))
                .ok(),
            Some(None)
        );
    }

    #[test]
    fn rejects_a_batch_that_splits_a_record() {
        let mut sync = sync_of(vec![0x0503]);
        let result = sync.take(&read_reply(HEART_RATE_KEY, &[0; 7]));

        assert_eq!(
            result
                .err()
                .and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::InvalidRecordLength {
                length: 7,
                record_length: 6
            })
        );
    }

    #[test]
    fn counts_steps_across_batches_from_the_previous_batch_total() {
        let mut sync = sync_of(vec![0x0502]);
        let first_batch = [
            activity(SEVEN_AM, [0x00, 0x03, 0xE8]),
            activity(EIGHT_AM, [0x00, 0x04, 0xB0]),
        ]
        .concat();
        let _ = sync.take(&read_reply(ACTIVITY_KEY, &first_batch));
        let _ = sync.take(&delete_reply(ACTIVITY_KEY));

        assert_eq!(
            samples_of(
                &mut sync,
                &read_reply(ACTIVITY_KEY, &activity(NINE_AM, [0x00, 0x05, 0xDC]))
            ),
            Some(vec![Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_923_000),
                measurement: Measurement::StepCount(300),
            }])
        );
    }

    #[test]
    fn counts_steps_from_the_last_activity_of_an_earlier_session() {
        let earlier = ActivityRecord {
            at: DeviceTime(849_250_800),
            daily_steps: 1_000,
        };
        let mut sync = HistorySync::new(&watch(vec![0x0502]), INDIA, Some(earlier));

        assert_eq!(
            samples_of(
                &mut sync,
                &read_reply(ACTIVITY_KEY, &activity(EIGHT_AM, [0x00, 0x04, 0xB0]))
            ),
            Some(vec![Sample {
                start: UnixSeconds(1_795_915_800),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::StepCount(200),
            }])
        );
    }

    #[test]
    fn remembers_the_latest_activity_record() {
        let mut sync = sync_of(vec![0x0502]);
        let _ = sync.take(&read_reply(
            ACTIVITY_KEY,
            &activity(EIGHT_AM, [0x00, 0x04, 0xB0]),
        ));

        assert_eq!(
            sync.last_activity(),
            Some(ActivityRecord {
                at: DeviceTime(849_254_400),
                daily_steps: 1_200
            })
        );
    }
}
