use super::{Error, Payload};

const NO_DATA: u8 = 0xFF;
const FRAME_INDEX_OFFSET: usize = 0;
const FRAME_COUNT_OFFSET: usize = 1;
const SLOTS_OFFSET: usize = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryTransfer {
    InProgress,
    NoData,
    Complete(Vec<Payload>),
}

/// Collects a multi-frame history reply: header frame 0 holds the frame count, then frames 1 to count - 1 follow.
#[derive(Debug, Default)]
pub struct HistoryReceiver {
    frames: Vec<Payload>,
}

impl HistoryReceiver {
    pub fn push(&mut self, payload: &Payload) -> Result<HistoryTransfer, Error> {
        let index = payload[FRAME_INDEX_OFFSET];
        if self.frames.is_empty() && index == NO_DATA {
            return Ok(HistoryTransfer::NoData);
        }
        let expected = self.frames.len();
        if usize::from(index) != expected {
            self.frames.clear();
            return Err(Error::FrameOutOfOrder {
                expected,
                actual: usize::from(index),
            });
        }
        self.frames.push(*payload);
        if self.frames.len() < usize::from(self.frames[0][FRAME_COUNT_OFFSET]) {
            return Ok(HistoryTransfer::InProgress);
        }
        Ok(HistoryTransfer::Complete(std::mem::take(&mut self.frames)))
    }
}

/// The slot bytes of frames 2 onwards, which follow the frame index.
pub(super) fn later_slots(frames: &[Payload]) -> impl Iterator<Item = u8> + '_ {
    frames
        .iter()
        .flat_map(|frame| frame[SLOTS_OFFSET..].iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qc_ring::frame::padded_payload;

    #[test]
    fn reports_no_data_when_the_first_frame_index_is_ff() {
        let mut receiver = HistoryReceiver::default();

        assert_eq!(
            receiver.push(&padded_payload(&[0xFF])),
            Ok(HistoryTransfer::NoData)
        );
    }

    #[test]
    fn completes_once_the_frame_counted_in_the_header_arrives() {
        let mut receiver = HistoryReceiver::default();
        let header = padded_payload(&[0, 3]);
        let first = padded_payload(&[1, 0xAA]);
        let last = padded_payload(&[2, 0xBB]);
        let progress = [header, first].map(|frame| receiver.push(&frame));

        assert_eq!(
            (progress, receiver.push(&last)),
            (
                [
                    Ok(HistoryTransfer::InProgress),
                    Ok(HistoryTransfer::InProgress)
                ],
                Ok(HistoryTransfer::Complete(vec![header, first, last]))
            )
        );
    }

    #[test]
    fn rejects_a_skipped_frame_and_starts_over() {
        let mut receiver = HistoryReceiver::default();
        let _ = receiver.push(&padded_payload(&[0, 3]));
        let skipped = receiver.push(&padded_payload(&[2]));
        let restart = receiver.push(&padded_payload(&[0, 1]));

        assert_eq!(
            (skipped, restart.is_ok()),
            (
                Err(Error::FrameOutOfOrder {
                    expected: 1,
                    actual: 2
                }),
                true
            )
        );
    }
}
