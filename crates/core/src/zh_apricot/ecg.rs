use super::Error;
use super::records::{big_endian_series, record_time};
use crate::protobuf::{Field, find_varint};
use crate::readings::EcgRecording;
use crate::time::{LocalDateTime, UtcOffset};

const UPLOAD_COMMAND_FIELD: u32 = 2;
const SAMPLES_FIELD: u32 = 4;
const START_UPLOAD: u64 = 1;
const UPLOADING: u64 = 2;
const END_UPLOAD: u64 = 3;
pub(super) const SAMPLE_RATE_HZ: u16 = 250;

/// One reply of a stored ECG upload: a start, the samples over several replies, then an end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EcgUploadReply {
    Started,
    /// Signed samples in the watch's own units.
    Samples(Vec<i16>),
    Ended {
        recorded_at: LocalDateTime,
    },
}

/// `SEOfflineEcgData`; only the end reply's record time is read.
pub(super) fn ecg_upload_reply(fields: &[Field<'_>]) -> Result<EcgUploadReply, Error> {
    match find_varint(fields, UPLOAD_COMMAND_FIELD).unwrap_or(0) {
        START_UPLOAD => Ok(EcgUploadReply::Started),
        UPLOADING => ecg_samples(fields, SAMPLES_FIELD).map(EcgUploadReply::Samples),
        END_UPLOAD => Ok(EcgUploadReply::Ended {
            recorded_at: record_time(fields)?,
        }),
        other => Err(Error::ValueOutOfRange {
            field: "ecg_command",
            value: other,
        }),
    }
}

/// Signed 16-bit big-endian samples in `field`.
pub(super) fn ecg_samples(fields: &[Field<'_>], field: u32) -> Result<Vec<i16>, Error> {
    Ok(big_endian_series(fields, field, "ecg_data")?
        .into_iter()
        .map(u16::cast_signed)
        .collect())
}

/// The samples of the stored ECG whose upload is in flight.
#[derive(Debug, Default)]
pub(super) struct StoredEcg {
    samples: Vec<i32>,
}

impl StoredEcg {
    /// The recording once the upload ends; a start drops what an upload begun again had sent.
    pub(super) fn take(
        &mut self,
        reply: EcgUploadReply,
        offset: UtcOffset,
    ) -> Result<Option<EcgRecording>, Error> {
        match reply {
            EcgUploadReply::Started => {
                self.samples.clear();
                Ok(None)
            }
            EcgUploadReply::Samples(samples) => {
                self.samples.extend(samples.into_iter().map(i32::from));
                Ok(None)
            }
            EcgUploadReply::Ended { recorded_at } => self.recording(recorded_at, offset).map(Some),
        }
    }

    /// Timed by the record's local wall time; the scale is not settled.
    fn recording(
        &mut self,
        recorded_at: LocalDateTime,
        offset: UtcOffset,
    ) -> Result<EcgRecording, Error> {
        Ok(EcgRecording {
            start: recorded_at
                .instant(offset)
                .ok_or(Error::RecordTimeOutOfRange)?,
            sample_rate_hz: SAMPLE_RATE_HZ,
            raw_samples: std::mem::take(&mut self.samples),
            microvolts_per_unit: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NOVEMBER_29_2026_08_30_15: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 8,
        minute: 30,
        second: 15,
    };

    fn ended() -> EcgUploadReply {
        EcgUploadReply::Ended {
            recorded_at: NOVEMBER_29_2026_08_30_15,
        }
    }

    /// The result of the last reply.
    fn upload(replies: Vec<EcgUploadReply>) -> Result<Option<EcgRecording>, Error> {
        let mut stored_ecg = StoredEcg::default();
        replies
            .into_iter()
            .try_fold(None, |_, reply| stored_ecg.take(reply, INDIA))
    }

    fn raw_samples(replies: Vec<EcgUploadReply>) -> Option<Vec<i32>> {
        Some(upload(replies).ok()??.raw_samples)
    }

    #[test]
    fn joins_the_samples_of_every_data_reply_in_order() {
        let replies = vec![
            EcgUploadReply::Started,
            EcgUploadReply::Samples(vec![258, -200]),
            EcgUploadReply::Samples(vec![127]),
            ended(),
        ];

        assert_eq!(raw_samples(replies), Some(vec![258, -200, 127]));
    }

    #[test]
    fn drops_the_samples_of_an_upload_the_watch_starts_again() {
        let replies = vec![
            EcgUploadReply::Samples(vec![258]),
            EcgUploadReply::Started,
            EcgUploadReply::Samples(vec![127]),
            ended(),
        ];

        assert_eq!(raw_samples(replies), Some(vec![127]));
    }

    #[test]
    fn starts_the_recording_at_the_record_time_in_the_watch_offset() {
        let start = upload(vec![ended()]).map(|recording| recording.map(|ecg| ecg.start));

        assert_eq!(start, Ok(Some(UnixSeconds(1_795_921_215))));
    }
}
