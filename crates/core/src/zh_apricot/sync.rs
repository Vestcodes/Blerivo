use std::collections::VecDeque;

use super::Error;
use super::ecg::StoredEcg;
use super::history::{
    FitnessKind, FitnessRecordId, confirm_fitness_record_command, request_fitness_record_command,
};
use super::records::{FitnessRecord, decode_fitness_record};
use super::vitals::{heart_rate_spot_samples, spo2_spot_samples, stress_spot_samples};
use crate::readings::{EcgRecording, Sample};
use crate::time::UtcOffset;

/// The record kinds whose readings have documented units, and stored ECG in raw units; the sync leaves the others
/// on the watch.
const SYNCED_KINDS: [FitnessKind; 11] = [
    FitnessKind::Daily,
    FitnessKind::Sleep,
    FitnessKind::ContinuousHeartRate,
    FitnessKind::OfflineHeartRate,
    FitnessKind::ContinuousSpo2,
    FitnessKind::OfflineSpo2,
    FitnessKind::ContinuousStress,
    FitnessKind::OfflineStress,
    FitnessKind::ContinuousTemperature,
    FitnessKind::OfflineEcg,
    FitnessKind::RespiratoryRate,
];

/// The listed records the sync fetches one at a time, in list order.
pub(super) struct HistorySync {
    fetching: FitnessRecordId,
    queued: VecDeque<FitnessRecordId>,
    stored_ecg: StoredEcg,
}

/// A fetched record's readings and the confirm the vendor sends once it is parsed.
pub(super) struct Fetched {
    pub(super) samples: Vec<Sample>,
    pub(super) ecg_recordings: Vec<EcgRecording>,
    pub(super) confirm: Vec<u8>,
}

impl HistorySync {
    /// `None` when the watch holds no record the sync takes.
    pub(super) fn start(ids: Vec<FitnessRecordId>) -> Option<Self> {
        let mut synced: VecDeque<_> = ids
            .into_iter()
            .filter(|id| SYNCED_KINDS.contains(&id.kind))
            .collect();
        let fetching = synced.pop_front()?;
        Some(HistorySync {
            fetching,
            queued: synced,
            stored_ecg: StoredEcg::default(),
        })
    }

    pub(super) fn request(&self) -> Vec<u8> {
        request_fitness_record_command(&self.fetching)
    }

    /// `None` while a stored ECG is still arriving: it is confirmed only once its upload ends.
    pub(super) fn take(
        &mut self,
        reply: &[u8],
        offset: UtcOffset,
    ) -> Result<Option<Fetched>, Error> {
        match decode_fitness_record(reply)? {
            FitnessRecord::OfflineEcg(upload) => Ok(self
                .stored_ecg
                .take(upload, offset)?
                .map(|recording| self.fetched(Vec::new(), vec![recording]))),
            record => Ok(Some(
                self.fetched(record_samples(&record, offset)?, Vec::new()),
            )),
        }
    }

    fn fetched(&self, samples: Vec<Sample>, ecg_recordings: Vec<EcgRecording>) -> Fetched {
        Fetched {
            samples,
            ecg_recordings,
            confirm: confirm_fitness_record_command(&self.fetching),
        }
    }

    /// The sync of the next record, or `None` after the last.
    pub(super) fn next(mut self) -> Option<Self> {
        let fetching = self.queued.pop_front()?;
        Some(HistorySync { fetching, ..self })
    }
}

/// The vendor only logs spot temperatures, the spacing of sleep HRV values is only inferred, and a stored ECG
/// gives a recording instead.
fn record_samples(record: &FitnessRecord, offset: UtcOffset) -> Result<Vec<Sample>, Error> {
    match record {
        FitnessRecord::Daily(day) => day.samples(offset),
        FitnessRecord::Sleep(session) => Ok(session.samples()),
        FitnessRecord::ContinuousHeartRate(day) => day.samples(offset),
        FitnessRecord::OfflineHeartRate(spots) => heart_rate_spot_samples(spots),
        FitnessRecord::ContinuousSpo2(day) => day.samples(offset),
        FitnessRecord::OfflineSpo2(spots) => spo2_spot_samples(spots),
        FitnessRecord::ContinuousStress(day) => day.samples(offset),
        FitnessRecord::OfflineStress(spots) => stress_spot_samples(spots),
        FitnessRecord::ContinuousTemperature(day) => day.samples(offset),
        FitnessRecord::RespiratoryRate(day) => day.samples(offset),
        FitnessRecord::OfflineTemperature(_)
        | FitnessRecord::SleepHrv(_)
        | FitnessRecord::OfflineEcg(_) => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zh_apricot::{SleepHrv, decode_fitness_id_list};

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    const DAILY_SLEEP_CONTINUOUS_AND_SPOT_RECORDS: [u8; 79] = [
        0x08, 0x70, 0x4A, 0x4B, 0x12, 0x49, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x0A, 0x15, 0x0A, 0x0B, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1C, 0x20, 0x17,
        0x28, 0x1E, 0x10, 0x01, 0x1A, 0x04, 0x08, 0x01, 0x10, 0x64, 0x0A, 0x0B, 0x0A, 0x07, 0x08,
        0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10, 0x02, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F,
        0x10, 0x0B, 0x18, 0x1D, 0x10, 0x03, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x05,
    ];
    const SPOT_TEMPERATURE_ONLY: [u8; 19] = [
        0x08, 0x70, 0x4A, 0x0F, 0x12, 0x0D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x09,
    ];
    const DAILY_AND_SPOT_SPO2: [u8; 30] = [
        0x08, 0x70, 0x4A, 0x1A, 0x12, 0x18, 0x0A, 0x09, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x10, 0x05,
    ];
    const SPOT_SPO2_RECORD: [u8; 31] = [
        0x08, 0x71, 0x4A, 0x1B, 0x4A, 0x19, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x05, 0x12, 0x0A, 0x0A, 0x08, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10,
        0x61,
    ];

    const RESPIRATORY_RATE_ONLY: [u8; 19] = [
        0x08, 0x70, 0x4A, 0x0F, 0x12, 0x0D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x10, 0x13,
    ];

    const STORED_ECG_LIST: [u8; 25] = [
        0x08, 0x70, 0x4A, 0x15, 0x12, 0x13, 0x0A, 0x11, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B,
        0x18, 0x1D, 0x20, 0x08, 0x28, 0x1E, 0x30, 0x0F, 0x10, 0x0A,
    ];
    const ECG_UPLOAD_STARTED: [u8; 9] = [0x08, 0x71, 0x4A, 0x05, 0x82, 0x01, 0x02, 0x10, 0x01];
    const ECG_SAMPLES: [u8; 15] = [
        0x08, 0x71, 0x4A, 0x0B, 0x82, 0x01, 0x08, 0x10, 0x02, 0x22, 0x04, 0x01, 0x02, 0xFF, 0x38,
    ];
    const ECG_UPLOAD_ENDED: [u8; 28] = [
        0x08, 0x71, 0x4A, 0x18, 0x82, 0x01, 0x15, 0x0A, 0x11, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10,
        0x0B, 0x18, 0x1D, 0x20, 0x08, 0x28, 0x1E, 0x30, 0x0F, 0x10, 0x0A, 0x10, 0x03,
    ];
    const ECG_CONFIRM: [u8; 23] = [
        0x08, 0x73, 0x4A, 0x13, 0x0A, 0x11, 0x0A, 0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D,
        0x20, 0x08, 0x28, 0x1E, 0x30, 0x0F, 0x10, 0x0A,
    ];

    fn started(list: &[u8]) -> Option<HistorySync> {
        HistorySync::start(decode_fitness_id_list(list).ok()?)
    }

    #[test]
    fn fetches_each_listed_record_of_a_synced_kind_in_list_order() {
        let mut kinds = Vec::new();
        let mut sync = started(&DAILY_SLEEP_CONTINUOUS_AND_SPOT_RECORDS);
        while let Some(current) = sync {
            kinds.push(current.fetching.kind);
            sync = current.next();
        }

        assert_eq!(
            kinds,
            vec![
                FitnessKind::Daily,
                FitnessKind::Sleep,
                FitnessKind::ContinuousHeartRate,
                FitnessKind::OfflineHeartRate,
                FitnessKind::OfflineSpo2
            ]
        );
    }

    #[test]
    fn has_nothing_to_fetch_when_only_unsynced_records_are_listed() {
        assert!(started(&SPOT_TEMPERATURE_ONLY).is_none());
    }

    #[test]
    fn confirms_the_fetched_record_by_echoing_its_id() {
        let confirm = started(&DAILY_AND_SPOT_SPO2)
            .and_then(|sync| sync.next())
            .and_then(|mut sync| sync.take(&SPOT_SPO2_RECORD, INDIA).ok().flatten())
            .map(|fetched| fetched.confirm);

        assert_eq!(
            confirm,
            Some(vec![
                0x08, 0x73, 0x4A, 0x0D, 0x0A, 0x0B, 0x0A, 0x07, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18,
                0x1D, 0x10, 0x05
            ])
        );
    }

    #[test]
    fn holds_the_confirm_of_a_stored_ecg_until_its_upload_ends() {
        let confirms = started(&STORED_ECG_LIST).map(|mut sync| {
            [
                ECG_UPLOAD_STARTED.as_slice(),
                &ECG_SAMPLES,
                &ECG_UPLOAD_ENDED,
            ]
            .map(|reply| {
                let fetched = sync.take(reply, INDIA).ok().flatten();
                fetched.map(|fetched| fetched.confirm)
            })
        });

        assert_eq!(confirms, Some([None, None, Some(ECG_CONFIRM.to_vec())]));
    }

    #[test]
    fn fetches_a_listed_respiratory_rate_record() {
        assert_eq!(
            started(&RESPIRATORY_RATE_ONLY).map(|sync| sync.fetching.kind),
            Some(FitnessKind::RespiratoryRate)
        );
    }

    #[test]
    fn leaves_a_record_without_documented_units_without_samples() {
        let record = FitnessRecord::SleepHrv(SleepHrv {
            values: vec![45, 50],
        });

        assert_eq!(record_samples(&record, INDIA), Ok(Vec::new()));
    }
}
