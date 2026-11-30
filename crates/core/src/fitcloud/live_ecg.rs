use super::{Error, Packet};
use crate::readings::EcgRecording;
use crate::session::Clock;
use crate::time::UnixSeconds;

const DATA_COMMAND: u8 = 0x05;
const ECG_STATUS_KEY: u8 = 0x41;
const STARTED: u8 = 1;
const MILLISECONDS_PER_SECOND: u16 = 1000;
/// The watch reports 0 ms per sample when it does not say.
const DEFAULT_SAMPLE_RATE_HZ: u16 = 100;
const SAMPLE_LENGTH: usize = 2;
const START_REPLY_LENGTH: usize = 2;

/// A live ECG: the watch answers the start with `[1, ms per sample]`, then streams unframed samples until a
/// 05/41 whose first byte is not 1 ends it.
pub(super) struct LiveEcg {
    clock: Clock,
    phase: Phase,
}

enum Phase {
    AwaitingStart,
    Receiving {
        sample_rate_hz: u16,
        start: Option<UnixSeconds>,
    },
}

impl LiveEcg {
    pub(super) fn new(clock: Clock) -> Self {
        LiveEcg {
            clock,
            phase: Phase::AwaitingStart,
        }
    }

    /// Between the start reply and the end packet, when the watch streams without framing.
    pub(super) fn is_receiving_raw_stream(&self) -> bool {
        matches!(self.phase, Phase::Receiving { .. })
    }

    /// Whether the watch has ended the recording; other packets go by unread.
    pub(super) fn take_packet(&mut self, packet: &Packet) -> Result<bool, Error> {
        if !packet.is(DATA_COMMAND, ECG_STATUS_KEY) {
            return Ok(false);
        }
        match self.phase {
            Phase::AwaitingStart => self.start(&packet.value).map(|()| false),
            Phase::Receiving { .. } => Ok(packet
                .value
                .first()
                .is_some_and(|&status| status != STARTED)),
        }
    }

    /// One notification's samples; every one carries the start of the recording.
    pub(super) fn take_raw_stream(&mut self, notification: &[u8]) -> Option<EcgRecording> {
        let Phase::Receiving {
            sample_rate_hz,
            start,
        } = &mut self.phase
        else {
            return None;
        };
        let raw_samples: Vec<i32> = notification
            .as_chunks::<SAMPLE_LENGTH>()
            .0
            .iter()
            .map(|&bytes| i32::from(u16::from_be_bytes(bytes)))
            .collect();
        if raw_samples.is_empty() {
            return None;
        }
        Some(EcgRecording {
            start: *start.get_or_insert_with(self.clock),
            sample_rate_hz: *sample_rate_hz,
            raw_samples,
            microvolts_per_unit: None,
        })
    }

    fn start(&mut self, value: &[u8]) -> Result<(), Error> {
        let &[status, milliseconds_per_sample, ..] = value else {
            return Err(Error::ValueTooShort {
                length: value.len(),
                minimum: START_REPLY_LENGTH,
            });
        };
        if status != STARTED {
            return Err(Error::EcgStartFailed { status });
        }
        self.phase = Phase::Receiving {
            sample_rate_hz: MILLISECONDS_PER_SECOND
                .checked_div(u16::from(milliseconds_per_sample))
                .unwrap_or(DEFAULT_SAMPLE_RATE_HZ),
            start: None,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    static CLOCK_SECONDS: AtomicU32 = AtomicU32::new(1_796_000_000);

    fn advancing_clock() -> UnixSeconds {
        UnixSeconds(CLOCK_SECONDS.fetch_add(1, Ordering::SeqCst))
    }

    fn status(value: &[u8]) -> Packet {
        Packet {
            command: DATA_COMMAND,
            key: ECG_STATUS_KEY,
            value: value.to_vec(),
        }
    }

    fn receiving(start_reply: &[u8]) -> LiveEcg {
        let mut ecg = LiveEcg::new(advancing_clock);
        ecg.take_packet(&status(start_reply)).unwrap();
        ecg
    }

    #[test]
    fn expects_no_raw_stream_before_the_start_reply() {
        assert!(!LiveEcg::new(advancing_clock).is_receiving_raw_stream());
    }

    #[test]
    fn expects_a_raw_stream_once_the_watch_reports_the_start() {
        assert!(receiving(&[1, 4]).is_receiving_raw_stream());
    }

    #[test]
    fn derives_the_sample_rate_from_the_milliseconds_per_sample() {
        let recording = receiving(&[1, 8]).take_raw_stream(&[0, 1]);

        assert_eq!(recording.map(|piece| piece.sample_rate_hz), Some(125));
    }

    #[test]
    fn takes_100_hz_when_the_watch_reports_0_milliseconds() {
        let recording = receiving(&[1, 0]).take_raw_stream(&[0, 1]);

        assert_eq!(recording.map(|piece| piece.sample_rate_hz), Some(100));
    }

    #[test]
    fn dates_every_piece_by_the_arrival_of_the_first() {
        let mut ecg = receiving(&[1, 4]);
        let first = ecg.take_raw_stream(&[0, 1]).map(|piece| piece.start);
        let second = ecg.take_raw_stream(&[0, 2]).map(|piece| piece.start);

        assert_eq!(first, second);
    }

    #[test]
    fn drops_the_odd_byte_of_a_notification() {
        let recording = receiving(&[1, 4]).take_raw_stream(&[0, 1, 0xFF]);

        assert_eq!(recording.map(|piece| piece.raw_samples), Some(vec![1]));
    }

    #[test]
    fn gives_no_piece_for_an_empty_notification() {
        assert_eq!(receiving(&[1, 4]).take_raw_stream(&[]), None);
    }

    #[test]
    fn fails_when_the_start_reply_does_not_say_started() {
        assert_eq!(
            LiveEcg::new(advancing_clock).take_packet(&status(&[2, 4])),
            Err(Error::EcgStartFailed { status: 2 })
        );
    }

    #[test]
    fn rejects_a_start_reply_without_the_sample_interval() {
        assert_eq!(
            LiveEcg::new(advancing_clock).take_packet(&status(&[1])),
            Err(Error::ValueTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn ends_when_the_status_is_not_1() {
        assert_eq!(receiving(&[1, 4]).take_packet(&status(&[0; 10])), Ok(true));
    }

    #[test]
    fn goes_on_while_the_status_is_1() {
        let mut still_started = [0; 10];
        still_started[0] = 1;

        assert_eq!(
            receiving(&[1, 4]).take_packet(&status(&still_started)),
            Ok(false)
        );
    }

    #[test]
    fn ignores_a_battery_push() {
        let battery = Packet {
            command: 0x02,
            key: 0xCA,
            value: vec![1],
        };

        assert_eq!(receiving(&[1, 4]).take_packet(&battery), Ok(false));
    }
}
