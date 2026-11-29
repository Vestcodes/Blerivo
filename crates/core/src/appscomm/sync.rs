use super::Error;
use super::history::{
    SleepRecord, data_counts_request, decode_data_counts, decode_heart_rate_counts,
    decode_heart_rate_record, decode_sleep_record, decode_sport_record, decode_stress_record,
    delete_heart_rate_records_request, delete_stress_records_request, heart_rate_count_request,
    heart_rate_records_request, sleep_records_request, sport_records_request,
    stress_records_request, vision_heart_rate_records_request, vision_sleep_records_request,
};
use super::link::Reply;
use crate::readings::Sample;

/// NoiseFit's history read after the clock: counts, activity, heart rate, then sleep. ColorFit Vision also reads
/// stress and SpO2, and deletes the heart-rate and stress records it has read.
pub(super) struct HistorySync {
    fetch: Fetch,
    plan: Plan,
    last_sleep: Option<SleepRecord>,
}

/// What the count replies have told the sync so far.
#[derive(Debug, Clone, Copy)]
struct Plan {
    form: Form,
    stress: u16,
    sleep: u16,
}

/// Only ColorFit Vision answers the heart-rate count with a stress count, and it reads with its own requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Sdk,
    Vision,
}

#[derive(Debug, Clone, Copy)]
enum Fetch {
    Counts,
    Records { history: History, count: u16 },
    HeartRateCount,
    DeletingHeartRates,
    DeletingStress,
    SleepCounts,
    Done,
}

#[derive(Debug, Clone, Copy)]
enum History {
    Sport,
    HeartRate,
    Stress,
    Sleep,
}

/// A reply the current request waits for: either more records follow, or the request is answered.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Taken {
    Waiting(Vec<Sample>),
    Answered(Vec<Sample>),
}

impl HistorySync {
    pub(super) fn new() -> Self {
        HistorySync {
            fetch: Fetch::Counts,
            plan: Plan {
                form: Form::Sdk,
                stress: 0,
                sleep: 0,
            },
            last_sleep: None,
        }
    }

    /// The frame to send next, or `None` once the history is read.
    pub(super) fn request(&self) -> Option<Vec<u8>> {
        match self.fetch {
            Fetch::Counts | Fetch::SleepCounts => Some(data_counts_request()),
            Fetch::Records { history, .. } => Some(self.records_request(history)),
            Fetch::HeartRateCount => Some(heart_rate_count_request()),
            Fetch::DeletingHeartRates => Some(delete_heart_rate_records_request()),
            Fetch::DeletingStress => Some(delete_stress_records_request()),
            Fetch::Done => None,
        }
    }

    fn records_request(&self, history: History) -> Vec<u8> {
        match (history, self.plan.form) {
            (History::Sport, _) => sport_records_request(),
            (History::HeartRate, Form::Sdk) => heart_rate_records_request(),
            (History::HeartRate, Form::Vision) => vision_heart_rate_records_request(),
            (History::Stress, _) => stress_records_request(),
            (History::Sleep, Form::Sdk) => sleep_records_request(),
            (History::Sleep, Form::Vision) => vision_sleep_records_request(),
        }
    }

    /// `None` for a reply the current request does not wait for.
    pub(super) fn take(&mut self, reply: Reply) -> Result<Option<Taken>, Error> {
        let answered = Taken::Answered(Vec::new());
        match (self.fetch, reply) {
            (Fetch::Counts, Reply::Data(payload)) => {
                let counts = decode_data_counts(payload)?;
                self.plan.sleep = counts.sleep;
                self.fetch = records_or(History::Sport, counts.sport, Fetch::HeartRateCount);
                Ok(Some(answered))
            }
            (Fetch::Records { history, count }, Reply::Data(payload)) => {
                self.take_record(history, count, payload).map(Some)
            }
            (Fetch::HeartRateCount, Reply::Data(payload)) => {
                self.take_heart_rate_counts(payload)?;
                Ok(Some(answered))
            }
            (Fetch::DeletingHeartRates, Reply::Acknowledged) => {
                self.fetch = self.stress_or_sleep();
                Ok(Some(answered))
            }
            (Fetch::DeletingStress, Reply::Acknowledged) => {
                self.fetch = self.sleep();
                Ok(Some(answered))
            }
            (Fetch::SleepCounts, Reply::Data(payload)) => {
                let sleep = decode_data_counts(payload)?.sleep;
                self.fetch = records_or(History::Sleep, sleep, Fetch::Done);
                Ok(Some(answered))
            }
            _ => Ok(None),
        }
    }

    fn take_heart_rate_counts(&mut self, payload: &[u8]) -> Result<(), Error> {
        let counts = decode_heart_rate_counts(payload)?;
        self.plan.form = counts.stress.map_or(Form::Sdk, |_| Form::Vision);
        self.plan.stress = counts.stress.unwrap_or(0);
        self.fetch = if counts.heart_rate > 0 {
            Fetch::Records {
                history: History::HeartRate,
                count: counts.heart_rate,
            }
        } else {
            self.after_heart_rates()
        };
        Ok(())
    }

    /// One frame per record; the read ends with the record numbered as the count.
    fn take_record(
        &mut self,
        history: History,
        count: u16,
        payload: &[u8],
    ) -> Result<Taken, Error> {
        let (index, samples) = self.read_record(history, payload)?;
        if index < count {
            return Ok(Taken::Waiting(samples));
        }
        self.fetch = self.after_records(history);
        Ok(Taken::Answered(samples))
    }

    fn read_record(
        &mut self,
        history: History,
        payload: &[u8],
    ) -> Result<(u16, Vec<Sample>), Error> {
        match history {
            History::Sport => {
                let record = decode_sport_record(payload)?;
                Ok((record.index, vec![record.sample()]))
            }
            History::HeartRate => {
                let record = decode_heart_rate_record(payload)?;
                Ok((record.index, vec![record.sample()]))
            }
            History::Stress => {
                let record = decode_stress_record(payload)?;
                Ok((record.index, record.samples()))
            }
            History::Sleep => {
                let record = decode_sleep_record(payload)?;
                let previous = self.last_sleep.replace(record);
                let stage = previous.and_then(|previous| previous.sample_until(record.at));
                Ok((record.index, stage.into_iter().collect()))
            }
        }
    }

    fn after_records(&self, history: History) -> Fetch {
        match history {
            History::Sport => Fetch::HeartRateCount,
            History::HeartRate => match self.plan.form {
                Form::Sdk => self.sleep(),
                Form::Vision => Fetch::DeletingHeartRates,
            },
            History::Stress => Fetch::DeletingStress,
            History::Sleep => Fetch::Done,
        }
    }

    fn after_heart_rates(&self) -> Fetch {
        match self.plan.form {
            Form::Sdk => self.sleep(),
            Form::Vision => self.stress_or_sleep(),
        }
    }

    fn stress_or_sleep(&self) -> Fetch {
        records_or(History::Stress, self.plan.stress, self.sleep())
    }

    /// NoiseFit asks the SDK watches for their counts again before sleep; Vision reads with the first count.
    fn sleep(&self) -> Fetch {
        match self.plan.form {
            Form::Sdk => Fetch::SleepCounts,
            Form::Vision => records_or(History::Sleep, self.plan.sleep, Fetch::Done),
        }
    }
}

/// The vendor reads a history only when its count is above zero.
fn records_or(history: History, count: u16, otherwise: Fetch) -> Fetch {
    if count > 0 {
        Fetch::Records { history, count }
    } else {
        otherwise
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COUNTS_REQUEST: [u8; 7] = [0x6F, 0x52, 0x70, 0x01, 0x00, 0x00, 0x8F];
    const HEART_RATE_COUNT_REQUEST: [u8; 7] = [0x6F, 0x59, 0x70, 0x01, 0x00, 0x00, 0x8F];
    const SDK_HEART_RATES_REQUEST: [u8; 7] = [0x6F, 0x5B, 0x70, 0x01, 0x00, 0x00, 0x8F];
    const SDK_SLEEP_REQUEST: [u8; 7] = [0x6F, 0x56, 0x70, 0x01, 0x00, 0x00, 0x8F];
    const VISION_SLEEP_REQUEST: [u8; 8] = [0x6F, 0x56, 0x70, 0x02, 0x00, 0x00, 0x00, 0x8F];
    const NO_SPORT_TWO_NIGHTS: [u8; 4] = [0x00, 0x00, 0x02, 0x00];
    const NO_SPORT_NO_SLEEP: [u8; 4] = [0x00, 0x00, 0x00, 0x00];
    const TWO_HEART_RATES: [u8; 2] = [0x02, 0x00];
    const NO_HEART_RATES: [u8; 2] = [0x00, 0x00];
    const VISION_NO_RECORDS: [u8; 4] = [0x00, 0x00, 0x00, 0x00];
    const FIRST_HEART_RATE: [u8; 7] = [0x01, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x48];
    const LAST_HEART_RATE: [u8; 7] = [0x02, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x4B];

    /// Feeds the replies in order and keeps the outcome of the last one.
    fn sync_after(replies: &[Reply]) -> (HistorySync, Result<Option<Taken>, Error>) {
        let mut sync = HistorySync::new();
        let mut last = Ok(None);
        for reply in replies {
            last = sync.take(*reply);
        }
        (sync, last)
    }

    fn request_after(replies: &[Reply]) -> Option<Vec<u8>> {
        sync_after(replies).0.request()
    }

    #[test]
    fn skips_the_activity_read_when_the_watch_holds_none() {
        assert_eq!(
            request_after(&[Reply::Data(&NO_SPORT_TWO_NIGHTS)]),
            Some(HEART_RATE_COUNT_REQUEST.to_vec())
        );
    }

    #[test]
    fn reads_heart_rates_with_the_sdk_request_after_a_two_byte_count() {
        let replies = [
            Reply::Data(&NO_SPORT_TWO_NIGHTS),
            Reply::Data(&TWO_HEART_RATES),
        ];

        assert_eq!(
            request_after(&replies),
            Some(SDK_HEART_RATES_REQUEST.to_vec())
        );
    }

    #[test]
    fn asks_an_sdk_watch_for_its_counts_again_before_sleep() {
        let replies = [
            Reply::Data(&NO_SPORT_TWO_NIGHTS),
            Reply::Data(&TWO_HEART_RATES),
            Reply::Data(&FIRST_HEART_RATE),
            Reply::Data(&LAST_HEART_RATE),
        ];

        assert_eq!(request_after(&replies), Some(COUNTS_REQUEST.to_vec()));
    }

    #[test]
    fn reads_sdk_sleep_with_the_second_count() {
        let replies = [
            Reply::Data(&NO_SPORT_NO_SLEEP),
            Reply::Data(&NO_HEART_RATES),
            Reply::Data(&NO_SPORT_TWO_NIGHTS),
        ];

        assert_eq!(request_after(&replies), Some(SDK_SLEEP_REQUEST.to_vec()));
    }

    #[test]
    fn ends_when_the_second_count_holds_no_sleep() {
        let replies = [
            Reply::Data(&NO_SPORT_TWO_NIGHTS),
            Reply::Data(&NO_HEART_RATES),
            Reply::Data(&NO_SPORT_NO_SLEEP),
        ];

        assert_eq!(request_after(&replies), None);
    }

    #[test]
    fn reads_vision_sleep_with_the_first_count_when_no_stress_is_stored() {
        let replies = [
            Reply::Data(&NO_SPORT_TWO_NIGHTS),
            Reply::Data(&VISION_NO_RECORDS),
        ];

        assert_eq!(request_after(&replies), Some(VISION_SLEEP_REQUEST.to_vec()));
    }

    #[test]
    fn ends_a_vision_sync_without_sleep_once_stress_is_deleted() {
        let replies = [
            Reply::Data(&NO_SPORT_NO_SLEEP),
            Reply::Data(&[0x00, 0x00, 0x01, 0x00]),
            Reply::Data(&[
                0x01, 0x00, 0x80, 0xDB, 0x0B, 0x6B, 0x2C, 0x01, 0x2D, 0x00, 0x61,
            ]),
            Reply::Acknowledged,
        ];

        assert_eq!(request_after(&replies), None);
    }

    #[test]
    fn ignores_an_acknowledgement_while_waiting_for_counts() {
        assert_eq!(sync_after(&[Reply::Acknowledged]).1, Ok(None));
    }

    #[test]
    fn rejects_counts_without_sport_and_sleep() {
        assert_eq!(
            sync_after(&[Reply::Data(&[0x00])]).1,
            Err(Error::PayloadTooShort {
                length: 1,
                minimum: 4
            })
        );
    }
}
