use super::Error;
use super::frame::{ChunkKind, FileChunk, FileHeader, FileType};
use super::history::{FitnessRecordId, UploadOutcome, request_daily_upload_command};
use super::records::{FitnessRecord, decode_fitness_record, find_fitness_record};
use super::transfer::{LargeFile, LargeFileReceiver};
use crate::readings::Sample;
use crate::session::SessionError;
use crate::time::UtcOffset;

/// The daily file the watch sends for the listed records, joined from its header and chunks.
pub(super) struct DailyUpload {
    ids: Vec<FitnessRecordId>,
    receiver: LargeFileReceiver,
    file: Option<Vec<u8>>,
}

impl DailyUpload {
    pub(super) fn new(ids: Vec<FitnessRecordId>) -> Self {
        DailyUpload {
            ids,
            receiver: LargeFileReceiver::default(),
            file: None,
        }
    }

    /// Asks for every listed record, as the vendor does.
    pub(super) fn request(&self) -> Vec<u8> {
        request_daily_upload_command(&self.ids)
    }

    /// Logs and workout files are not this upload's.
    pub(super) fn start(&mut self, header: FileHeader) {
        if header.file_type == FileType::Daily {
            let file = self.receiver.start(header);
            self.keep(file);
        }
    }

    pub(super) fn append(&mut self, chunk: &FileChunk) -> Result<(), Error> {
        if chunk.kind == ChunkKind::Daily {
            let file = self.receiver.append(&chunk.data)?;
            self.keep(file);
        }
        Ok(())
    }

    fn keep(&mut self, file: Option<LargeFile>) {
        if let Some(file) = file {
            self.file = Some(file.bytes);
        }
    }

    /// Once the watch reports the file sent, the samples of each listed record found in it.
    pub(super) fn samples(
        self,
        outcome: UploadOutcome,
        offset: UtcOffset,
    ) -> Result<Vec<Sample>, SessionError> {
        if outcome != UploadOutcome::Success {
            return Err(Error::UploadFailed { outcome }.into());
        }
        let file = self.file.ok_or(Error::IncompleteUpload)?;
        let per_record = self
            .ids
            .iter()
            .filter_map(|id| find_fitness_record(&file, id))
            .map(|record| record_samples(record, offset))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(per_record.concat())
    }
}

/// Steps, sleep, SpO2, heart rate and stress have documented units; the vendor drops kinds it has no layout for.
fn record_samples(record: &[u8], offset: UtcOffset) -> Result<Vec<Sample>, SessionError> {
    match decode_fitness_record(record) {
        Ok(FitnessRecord::Daily(day)) => Ok(day.step_samples(offset)?),
        Ok(FitnessRecord::Sleep(sleep)) => Ok(sleep.session.samples()),
        Ok(FitnessRecord::SpotSpo2(spot)) => Ok(vec![spot.sample()?]),
        Ok(FitnessRecord::ContinuousHeartRate(day)) => Ok(day.samples(offset)?),
        Ok(FitnessRecord::ContinuousSpo2(day)) => Ok(day.samples(offset)?),
        Ok(FitnessRecord::ContinuousStress(day)) => Ok(day.samples(offset)?),
        Ok(
            FitnessRecord::EffectiveStanding(_)
            | FitnessRecord::ActivityDuration(_)
            | FitnessRecord::DrinkWater(_),
        )
        | Err(Error::UnsupportedRecord { .. }) => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Measurement;
    use crate::time::UnixSeconds;
    use crate::zh_berry::decode_fitness_id_list;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const SPOT_SPO2_LISTED: [u8; 38] = [
        0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72, 0x1F, 0xDA, 0x03, 0x1C, 0x0A, 0x1A, 0x0A, 0x18, 0x0A,
        0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x08, 0x28, 0x00, 0x30, 0x00, 0x10,
        0x05, 0x18, 0x0F, 0x20, 0x01, 0x28, 0xB3, 0x66,
    ];
    const SHORT_DAILY_LISTED: [u8; 38] = [
        0x08, 0x0B, 0x10, 0x8A, 0x01, 0x72, 0x1F, 0xDA, 0x03, 0x1C, 0x0A, 0x1A, 0x0A, 0x18, 0x0A,
        0x0D, 0x08, 0xEA, 0x0F, 0x10, 0x0B, 0x18, 0x1D, 0x20, 0x00, 0x28, 0x00, 0x30, 0x00, 0x10,
        0x00, 0x18, 0x64, 0x20, 0x01, 0x28, 0x91, 0x22,
    ];
    const SPOT_SPO2_RECORD: [u8; 15] = [
        0xEA, 0x07, 0x0B, 0x1D, 0x08, 0x00, 0x00, 0x05, 0x01, 0x28, 0x8E, 0x0B, 0x6B, 0x61, 0x00,
    ];
    const UNPARSED_KEY: [u8; 9] = [0xEA, 0x07, 0x0B, 0x1D, 0x09, 0x00, 0x00, 0x03, 0x01];
    const DAILY_KEY: [u8; 9] = [0xEA, 0x07, 0x0B, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x01];

    fn upload(listed: &[u8]) -> DailyUpload {
        DailyUpload::new(decode_fitness_id_list(listed).unwrap())
    }

    fn header(file_type: FileType, file_length: u32, data: &[u8]) -> FileHeader {
        FileHeader {
            serial: 0x20,
            file_type,
            file_length,
            data: data.to_vec(),
        }
    }

    fn chunk(kind: ChunkKind, data: &[u8]) -> FileChunk {
        FileChunk {
            kind,
            data: data.to_vec(),
        }
    }

    /// The record padded to its listed length with zeros.
    fn padded(key: &[u8], length: usize) -> Vec<u8> {
        let mut record = key.to_vec();
        record.resize(length, 0);
        record
    }

    fn uploaded(listed: &[u8], file: &[u8]) -> Result<Vec<Sample>, String> {
        let mut upload = upload(listed);
        upload.start(header(FileType::Daily, file.len() as u32, file));
        upload
            .samples(UploadOutcome::Success, INDIA)
            .map_err(|error| error.to_string())
    }

    fn error(result: Result<Vec<Sample>, SessionError>) -> Option<Error> {
        result
            .err()
            .and_then(|error| error.downcast_ref::<Error>().cloned())
    }

    fn spot_spo2_sample() -> Sample {
        Sample {
            start: UnixSeconds(1_795_919_400),
            end: UnixSeconds(1_795_919_400),
            measurement: Measurement::OxygenSaturation { percent: 97 },
        }
    }

    #[test]
    fn skips_a_listed_record_missing_from_the_file() {
        assert_eq!(
            uploaded(&SPOT_SPO2_LISTED, &padded(&UNPARSED_KEY, 20)),
            Ok(Vec::new())
        );
    }

    #[test]
    fn rejects_a_record_shorter_than_its_layout() {
        let mut upload = upload(&SHORT_DAILY_LISTED);
        upload.start(header(FileType::Daily, 100, &padded(&DAILY_KEY, 100)));

        assert!(matches!(
            error(upload.samples(UploadOutcome::Success, INDIA)),
            Some(Error::TooShort { .. })
        ));
    }

    #[test]
    fn fails_when_the_watch_reports_the_upload_failed() {
        let mut upload = upload(&SPOT_SPO2_LISTED);
        upload.start(header(FileType::Daily, 15, &SPOT_SPO2_RECORD));

        assert_eq!(
            error(upload.samples(UploadOutcome::Fail, INDIA)),
            Some(Error::UploadFailed {
                outcome: UploadOutcome::Fail
            })
        );
    }

    #[test]
    fn fails_when_the_file_is_reported_sent_before_all_of_it_arrived() {
        let mut upload = upload(&SPOT_SPO2_LISTED);
        upload.start(header(FileType::Daily, 15, &SPOT_SPO2_RECORD[..5]));

        assert_eq!(
            error(upload.samples(UploadOutcome::Success, INDIA)),
            Some(Error::IncompleteUpload)
        );
    }

    #[test]
    fn leaves_chunks_of_other_files_alone() {
        let mut upload = upload(&SPOT_SPO2_LISTED);
        upload.start(header(FileType::Daily, 15, &SPOT_SPO2_RECORD[..5]));
        let _ = upload.append(&chunk(ChunkKind::Log, &[0xFF; 10]));
        let _ = upload.append(&chunk(ChunkKind::Daily, &SPOT_SPO2_RECORD[5..]));

        assert_eq!(
            upload
                .samples(UploadOutcome::Success, INDIA)
                .map_err(|error| error.to_string()),
            Ok(vec![spot_spo2_sample()])
        );
    }

    #[test]
    fn leaves_a_log_file_alone() {
        let mut upload = upload(&SPOT_SPO2_LISTED);
        upload.start(header(FileType::Other(9), 15, &SPOT_SPO2_RECORD));

        assert_eq!(
            error(upload.samples(UploadOutcome::Success, INDIA)),
            Some(Error::IncompleteUpload)
        );
    }

    #[test]
    fn rejects_a_daily_chunk_before_its_header() {
        let mut upload = upload(&SPOT_SPO2_LISTED);

        assert_eq!(
            upload.append(&chunk(ChunkKind::Daily, &SPOT_SPO2_RECORD)),
            Err(Error::ChunkWithoutHeader)
        );
    }
}
