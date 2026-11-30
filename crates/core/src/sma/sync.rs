use std::mem::take;

use super::commands::{BoundWatch, SleepAlgorithm};
use super::frame::Frame;
use super::records::{
    ActivityRecord, History, SleepPoint, decode_activity_records, decode_blood_oxygen_records,
    decode_blood_pressure_records, decode_heart_rate_records,
    decode_heart_rate_variability_records, decode_sleep_points, decode_stress_records,
    decode_temperature_records, history_delete_request, history_read_request,
};
use super::sleep::sleep_samples;
use crate::readings::{InstantOutOfRange, Sample};
use crate::session::SessionError;
use crate::time::UtcOffset;

/// boAt's order, then heart rate variability.
const SYNCED_HISTORIES: [SyncedHistory; 8] = [
    SyncedHistory::Activity,
    SyncedHistory::Sleep,
    SyncedHistory::HeartRate,
    SyncedHistory::BloodPressure,
    SyncedHistory::Temperature,
    SyncedHistory::BloodOxygen,
    SyncedHistory::Stress,
    SyncedHistory::HeartRateVariability,
];
const FINAL_BATCH_MOST_RECORDS: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncedHistory {
    Activity,
    Sleep,
    HeartRate,
    BloodPressure,
    Temperature,
    BloodOxygen,
    Stress,
    HeartRateVariability,
}

impl SyncedHistory {
    fn history(self) -> History {
        match self {
            SyncedHistory::Activity => History::Activity,
            SyncedHistory::Sleep => History::Sleep,
            SyncedHistory::HeartRate => History::HeartRate,
            SyncedHistory::BloodPressure => History::BloodPressure,
            SyncedHistory::Temperature => History::Temperature,
            SyncedHistory::BloodOxygen => History::BloodOxygen,
            SyncedHistory::Stress => History::Stress,
            SyncedHistory::HeartRateVariability => History::HeartRateVariability,
        }
    }
}

/// Reads each history the watch lists, deletes every batch read, and reads again while a batch held several records.
pub(super) struct HistorySync {
    remaining: std::vec::IntoIter<SyncedHistory>,
    fetch: Fetch,
    offset: UtcOffset,
    last_activity: Option<ActivityRecord>,
    sleep_algorithm: SleepAlgorithm,
    sleep_points: Vec<SleepPoint>,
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
            sleep_algorithm: watch.sleep_algorithm,
            sleep_points: Vec::new(),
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
                read_again: more_follow(records),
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
            SyncedHistory::Sleep => self.read_sleep(payload),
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
            SyncedHistory::Stress => readings(decode_stress_records(payload)?, |record| {
                record.sample(offset)
            }),
            SyncedHistory::HeartRateVariability => {
                readings(decode_heart_rate_variability_records(payload)?, |record| {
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
            samples.extend(record.totals_since(self.last_activity, self.offset)?);
            self.last_activity = Some(*record);
        }
        Ok(Batch {
            records: records.len(),
            samples,
        })
    }

    /// boAt scores whole nights, so the points wait for the last batch.
    fn read_sleep(&mut self, payload: &[u8]) -> Result<Batch, SessionError> {
        let points = decode_sleep_points(payload)?;
        self.sleep_points.extend_from_slice(&points);
        let samples = if more_follow(points.len()) {
            Vec::new()
        } else {
            let night_points = take(&mut self.sleep_points);
            sleep_samples(&night_points, self.sleep_algorithm, self.offset)?
        };
        Ok(Batch {
            records: points.len(),
            samples,
        })
    }
}

/// The vendor reads a history again after a batch of several records.
fn more_follow(records: usize) -> bool {
    records > FINAL_BATCH_MOST_RECORDS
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
    use crate::readings::{Measurement, SleepStage};
    use crate::sma::{
        DailyTotals, DeviceId, DeviceTime, Error, KeyFlag, SleepAlgorithm, decode_frame,
        request_frame,
    };
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const ACTIVITY_KEY: u8 = 0x02;
    const HEART_RATE_KEY: u8 = 0x03;
    const SLEEP_KEY: u8 = 0x05;
    /// A start at 23:00 on the 28th and awake half an hour later.
    const SLEEP_START_THEN_AWAKE: [u8; 14] = [
        0x32, 0x9E, 0x19, 0x70, 0x11, 0x00, 0x00, 0x32, 0x9E, 0x20, 0x78, 0x03, 0x00, 0x00,
    ];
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

    fn activity_with_totals(at: [u8; 4], calories: [u8; 4], distance: [u8; 4]) -> Vec<u8> {
        [at.as_slice(), &[0x08, 0, 0, 0], &calories, &distance].concat()
    }

    fn without_totals(samples: Option<Vec<Sample>>) -> Option<Vec<Sample>> {
        samples.map(|samples| {
            samples
                .into_iter()
                .filter(|sample| matches!(sample.measurement, Measurement::StepCount(_)))
                .collect()
        })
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
    fn reads_the_listed_histories_in_boat_order() {
        let sync = sync_of(vec![0x050A, 0x050D, 0x0509, 0x0505, 0x0502]);

        assert_eq!(
            requests_until_done(sync),
            vec![
                history_read_request(History::Activity),
                history_read_request(History::Sleep),
                history_read_request(History::BloodOxygen),
                history_read_request(History::Stress),
                history_read_request(History::HeartRateVariability),
            ]
        );
    }

    fn sync_after_a_sleep_batch_of_two() -> HistorySync {
        let mut sync = sync_of(vec![0x0505]);
        let _ = sync.take(&read_reply(SLEEP_KEY, &SLEEP_START_THEN_AWAKE));
        let _ = sync.take(&delete_reply(SLEEP_KEY));
        sync
    }

    #[test]
    fn holds_sleep_back_while_more_batches_follow() {
        let mut sync = sync_of(vec![0x0505]);

        assert_eq!(
            samples_of(&mut sync, &read_reply(SLEEP_KEY, &SLEEP_START_THEN_AWAKE)),
            Some(Vec::new())
        );
    }

    #[test]
    fn scores_the_sleep_of_every_batch_once_the_last_one_arrives() {
        let mut sync = sync_after_a_sleep_batch_of_two();
        let sleep = |start, end, stage| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        };

        assert_eq!(
            samples_of(&mut sync, &read_reply(SLEEP_KEY, &[])),
            Some(vec![
                sleep(1_795_887_000, 1_795_887_900, SleepStage::Light),
                sleep(1_795_887_900, 1_795_888_800, SleepStage::Deep),
                sleep(1_795_888_800, 1_795_888_860, SleepStage::Awake),
            ])
        );
    }

    #[test]
    fn drops_a_stress_above_100_from_a_batch() {
        let mut sync = sync_of(vec![0x050D]);
        let in_and_out_of_scale = [
            0x32, 0x9E, 0x98, 0x00, 45, 0, 0x32, 0x9E, 0xA6, 0x10, 101, 0,
        ];

        assert_eq!(
            samples_of(&mut sync, &read_reply(0x0D, &in_and_out_of_scale))
                .map(|samples| samples.len()),
            Some(1)
        );
    }

    #[test]
    fn drops_a_heart_rate_variability_of_zero_from_a_batch() {
        let mut sync = sync_of(vec![0x050A]);
        let value_then_none = [
            0x32, 0x9E, 0x98, 0x00, 48, 55, 0x32, 0x9E, 0xA6, 0x10, 0, 55,
        ];

        assert_eq!(
            samples_of(&mut sync, &read_reply(0x0A, &value_then_none)),
            Some(vec![Sample {
                start: UnixSeconds(1_795_919_400),
                end: UnixSeconds(1_795_919_400),
                measurement: Measurement::HeartRateVariability { milliseconds: 48 },
            }])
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
            without_totals(samples_of(
                &mut sync,
                &read_reply(ACTIVITY_KEY, &activity(NINE_AM, [0x00, 0x05, 0xDC]))
            )),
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
            daily_totals: None,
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
                daily_steps: 1_200,
                daily_totals: Some(DailyTotals {
                    calories: 0,
                    distance: 0
                })
            })
        );
    }

    #[test]
    fn counts_distance_and_energy_across_batches_from_the_previous_batch_total() {
        let mut sync = sync_of(vec![0x0502]);
        let first_batch = [
            activity_with_totals(
                SEVEN_AM,
                100_000_u32.to_be_bytes(),
                3_000_000_u32.to_be_bytes(),
            ),
            activity_with_totals(
                EIGHT_AM,
                250_000_u32.to_be_bytes(),
                8_000_000_u32.to_be_bytes(),
            ),
        ]
        .concat();
        let _ = sync.take(&read_reply(ACTIVITY_KEY, &first_batch));
        let _ = sync.take(&delete_reply(ACTIVITY_KEY));
        let second_batch = activity_with_totals(
            NINE_AM,
            305_000_u32.to_be_bytes(),
            9_500_000_u32.to_be_bytes(),
        );
        let hour = |measurement| Sample {
            start: UnixSeconds(1_795_919_400),
            end: UnixSeconds(1_795_923_000),
            measurement,
        };

        assert_eq!(
            samples_of(&mut sync, &read_reply(ACTIVITY_KEY, &second_batch)),
            Some(vec![
                hour(Measurement::StepCount(0)),
                hour(Measurement::Distance { meters: 150 }),
                hour(Measurement::ActiveEnergy { joules: 23012 }),
            ])
        );
    }
}
