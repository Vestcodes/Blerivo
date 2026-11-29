use super::history::{UploadKind, upload_request};
use super::records::{
    ActivityRecord, HeartRateRecord, History, SleepRecord, Spo2Record, decode_history,
};
use super::sleep::sleep_samples;
use super::{Error, Frame};
use crate::readings::Sample;

/// boAt asks only for step frequency, then takes every type the watch uploads.
const REQUESTED_KIND: UploadKind = UploadKind::StepFrequency;

/// The 8803 upload frame by frame; stress has no documented scale and workouts are out of scope, so neither
/// becomes a sample.
#[derive(Debug, Default)]
pub(super) struct HistorySync {
    /// The last sleep record so far, which the first record of the next sleep frame ends.
    open_sleep: Option<SleepRecord>,
}

impl HistorySync {
    pub(super) fn request(&self) -> Vec<u8> {
        upload_request(REQUESTED_KIND)
    }

    pub(super) fn take(&mut self, frame: &Frame) -> Result<Vec<Sample>, Error> {
        let samples = match decode_history(frame)? {
            History::Activity(records) => records.iter().map(ActivityRecord::step_sample).collect(),
            History::HeartRate(records) => {
                records.iter().filter_map(HeartRateRecord::sample).collect()
            }
            History::Spo2(records) => records.iter().filter_map(Spo2Record::sample).collect(),
            History::Sleep(records) => self.continue_sleep(records),
            History::Workouts(_) | History::Stress(_) | History::NotDecoded { .. } => Vec::new(),
        };
        Ok(samples)
    }

    /// A night can span several sleep frames, so a frame's last stage waits for the next frame to end it.
    fn continue_sleep(&mut self, records: Vec<SleepRecord>) -> Vec<Sample> {
        let joined: Vec<SleepRecord> = self.open_sleep.into_iter().chain(records).collect();
        self.open_sleep = joined.last().copied();
        sleep_samples(&joined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::{Measurement, SleepStage};
    use crate::time::UnixSeconds;

    const LIGHT_AT_23_10: [u8; 10] = [0x12, 0x08, 0x08, 0xF0, 0xA3, 0xAC, 0xD8, 0x06, 0x10, 0x04];
    const DEEP_AT_00_30: [u8; 10] = [0x12, 0x08, 0x08, 0xB0, 0xC9, 0xAC, 0xD8, 0x06, 0x10, 0x05];
    const STRESS_42_AT_08_00: [u8; 12] = [
        0x12, 0x0A, 0x08, 0xA8, 0x9C, 0xAE, 0xD8, 0x06, 0x10, 0x2A, 0x18, 0x02,
    ];

    fn history(command: u16, payload: &[u8]) -> Frame {
        Frame {
            command,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn asks_for_the_documented_step_frequency_upload() {
        assert_eq!(
            HistorySync::default().request(),
            vec![0xEA, 0x04, 0x00, 0x1D, 0x00, 0x40, 0x08, 0xEF]
        );
    }

    #[test]
    fn ends_a_sleep_frames_last_stage_with_the_next_sleep_frame() {
        let mut sync = HistorySync::default();
        let _ = sync.take(&history(3002, &LIGHT_AT_23_10));

        assert_eq!(
            sync.take(&history(3002, &DEEP_AT_00_30)),
            Ok(vec![Sample {
                start: UnixSeconds(1_795_887_600),
                end: UnixSeconds(1_795_892_400),
                measurement: Measurement::Sleep(SleepStage::Light),
            }])
        );
    }

    #[test]
    fn takes_no_samples_from_stress_of_undocumented_scale() {
        let mut sync = HistorySync::default();

        assert_eq!(sync.take(&history(3007, &STRESS_42_AT_08_00)), Ok(vec![]));
    }

    #[test]
    fn fails_on_a_malformed_history_frame() {
        let mut sync = HistorySync::default();

        assert_eq!(
            sync.take(&history(3003, &[0x12, 0x01, 0x08])),
            Err(Error::Protobuf(crate::protobuf::Error::Truncated))
        );
    }
}
