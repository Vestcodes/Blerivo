use super::packet::answer;
use super::{
    DeviceInfo, Error, Feature, HistoryReceiver, MeasuredBloodPressureLayout, Packet,
    SleepDayStart, StepLayout, SyncType, blood_pressure_samples, decode_blood_pressure_history,
    decode_ecg_history, decode_heart_rate_history, decode_heart_rate_list,
    decode_measured_blood_pressure_history, decode_measured_history,
    decode_measured_temperature_history, decode_respiration_history, decode_sleep_history,
    decode_spo2_history, decode_step_history, decode_stress_history, decode_sync_check,
    decode_sync_size, decode_temperature_history, decode_timed_sleep_history, ecg_recordings,
    heart_rate_list_request, heart_rate_samples, measured_blood_pressure_samples,
    measured_heart_rate_samples, measured_spo2_samples, measured_temperature_samples,
    respiration_samples, sleep_change_samples, sleep_slot_samples, spo2_samples, step_samples,
    stress_samples, sync_accepted_request, sync_check_request, sync_request, sync_size_request,
    temperature_samples,
};
use crate::readings::{EcgRecording, Sample};
use crate::session::SessionError;
use crate::time::UtcOffset;

const NOTHING_PENDING: u32 = 0;

type StreamSamples = fn(&[u8], &DeviceInfo, UtcOffset) -> Result<Vec<Sample>, SessionError>;

/// A history type, the feature a watch needs for it, and how its stream becomes samples.
struct HistoryType {
    sync_type: SyncType,
    feature: Option<Feature>,
    samples: StreamSamples,
}

/// The vendor order of the types with documented units; the facts give steps and sleep no feature.
const HISTORY_TYPES: [HistoryType; 12] = [
    HistoryType {
        sync_type: SyncType::Steps,
        feature: None,
        samples: steps,
    },
    HistoryType {
        sync_type: SyncType::Sleep,
        feature: None,
        samples: sleep,
    },
    HistoryType {
        sync_type: SyncType::HeartRate,
        feature: Some(Feature::HEART_RATE_HISTORY),
        samples: heart_rate,
    },
    HistoryType {
        sync_type: SyncType::MeasuredHeartRate,
        feature: Some(Feature::MEASURED_HISTORY),
        samples: measured_heart_rate,
    },
    HistoryType {
        sync_type: SyncType::Spo2,
        feature: Some(Feature::SPO2_HISTORY),
        samples: spo2,
    },
    HistoryType {
        sync_type: SyncType::MeasuredSpo2,
        feature: Some(Feature::MEASURED_HISTORY),
        samples: measured_spo2,
    },
    HistoryType {
        sync_type: SyncType::BloodPressure,
        feature: Some(Feature::BLOOD_PRESSURE_HISTORY),
        samples: blood_pressure,
    },
    HistoryType {
        sync_type: SyncType::MeasuredBloodPressure,
        feature: Some(Feature::MEASURED_HISTORY),
        samples: measured_blood_pressure,
    },
    HistoryType {
        sync_type: SyncType::Respiration,
        feature: Some(Feature::RESPIRATION_HISTORY),
        samples: respiration,
    },
    HistoryType {
        sync_type: SyncType::Temperature,
        feature: Some(Feature::TEMPERATURE_HISTORY),
        samples: temperature,
    },
    HistoryType {
        sync_type: SyncType::MeasuredTemperature,
        feature: Some(Feature::MEASURED_HISTORY),
        samples: measured_temperature,
    },
    HistoryType {
        sync_type: SyncType::Stress,
        feature: Some(Feature::STRESS_HISTORY),
        samples: stress,
    },
];

/// The history the vendor app pulls after the clock: the pending size, the ECG gate, one transfer per type, the
/// heart-rate list, then the stored ECG. Today's totals are left out, as they repeat the step history without a time.
pub(super) struct HistorySync {
    plan: Plan,
    fetch: Fetch,
}

struct Plan {
    device: DeviceInfo,
    offset: UtcOffset,
    types: Vec<&'static HistoryType>,
}

enum Fetch {
    Size,
    SyncCheck,
    Transfer {
        position: usize,
        receiver: HistoryReceiver,
    },
    /// What follows the list depends on whether history was pending.
    HeartRateList(Box<Fetch>),
    EcgTransfer(HistoryReceiver),
    Done,
}

enum Taken {
    Unanswered(Fetch),
    Answered {
        samples: Vec<Sample>,
        ecg_recordings: Vec<EcgRecording>,
        /// The 05/20 that closes a transfer, sent before the next query.
        verdict: Option<Vec<u8>>,
        next: Fetch,
    },
}

/// The readings of a reply and the packets to send next.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Answered {
    pub(super) samples: Vec<Sample>,
    pub(super) ecg_recordings: Vec<EcgRecording>,
    pub(super) packets: Vec<Vec<u8>>,
}

impl HistorySync {
    pub(super) fn new(device: DeviceInfo, offset: UtcOffset) -> Self {
        let types = HISTORY_TYPES
            .iter()
            .filter(|history_type| {
                history_type
                    .feature
                    .is_none_or(|feature| device.supports(feature))
            })
            .collect();
        HistorySync {
            plan: Plan {
                device,
                offset,
                types,
            },
            fetch: Fetch::Size,
        }
    }

    pub(super) fn is_done(&self) -> bool {
        matches!(self.fetch, Fetch::Done)
    }

    pub(super) fn queries(&self) -> Vec<Vec<u8>> {
        self.fetch.queries(&self.plan)
    }

    /// What a packet that answers the current query brings, or `None` for any other packet.
    pub(super) fn take(&mut self, packet: &Packet) -> Result<Option<Answered>, SessionError> {
        let fetch = std::mem::replace(&mut self.fetch, Fetch::Done);
        match fetch.take(packet, &self.plan)? {
            Taken::Unanswered(fetch) => {
                self.fetch = fetch;
                Ok(None)
            }
            Taken::Answered {
                samples,
                ecg_recordings,
                verdict,
                next,
            } => {
                let packets = verdict
                    .into_iter()
                    .chain(next.queries(&self.plan))
                    .collect();
                self.fetch = next;
                Ok(Some(Answered {
                    samples,
                    ecg_recordings,
                    packets,
                }))
            }
        }
    }

    /// Between the ECG transfer's 05/07 and 05/08, when the watch streams without framing.
    pub(super) fn is_receiving_raw_stream(&self) -> bool {
        matches!(&self.fetch, Fetch::EcgTransfer(receiver) if receiver.is_open())
    }

    pub(super) fn take_raw_stream(&mut self, chunk: &[u8]) -> Result<(), Error> {
        match &mut self.fetch {
            Fetch::EcgTransfer(receiver) => receiver.push_raw(chunk),
            _ => Err(Error::TransferNotStarted),
        }
    }
}

impl Plan {
    /// Watches with ECG (feature 5) must allow the sync before any transfer.
    fn before_transfers(&self) -> Fetch {
        if self.device.supports(Feature::ECG) {
            return Fetch::SyncCheck;
        }
        self.transfer_from(0)
    }

    fn transfer_from(&self, position: usize) -> Fetch {
        if position < self.types.len() {
            return Fetch::Transfer {
                position,
                receiver: HistoryReceiver::default(),
            };
        }
        self.heart_rate_list_then(self.ecg_transfer())
    }

    fn heart_rate_list_then(&self, next: Fetch) -> Fetch {
        if self.device.supports(Feature::HEART_RATE_LIST) {
            return Fetch::HeartRateList(Box::new(next));
        }
        next
    }

    /// The vendor app reads the stored ECG (feature 5) last, and only when history is pending.
    fn ecg_transfer(&self) -> Fetch {
        if self.device.supports(Feature::ECG) {
            return Fetch::EcgTransfer(HistoryReceiver::default());
        }
        Fetch::Done
    }
}

impl Fetch {
    fn queries(&self, plan: &Plan) -> Vec<Vec<u8>> {
        match self {
            Fetch::Size => vec![sync_size_request()],
            Fetch::SyncCheck => vec![sync_check_request()],
            Fetch::Transfer { position, .. } => vec![sync_request(plan.types[*position].sync_type)],
            Fetch::HeartRateList(_) => vec![heart_rate_list_request()],
            Fetch::EcgTransfer(_) => vec![sync_request(SyncType::Ecg)],
            Fetch::Done => Vec::new(),
        }
    }

    fn take(self, packet: &Packet, plan: &Plan) -> Result<Taken, SessionError> {
        match self {
            Fetch::Size => take_size(packet, plan),
            Fetch::SyncCheck => take_sync_check(packet, plan),
            Fetch::Transfer { position, receiver } => {
                take_transfer(position, receiver, packet, plan)
            }
            Fetch::HeartRateList(next) => take_heart_rate_list(next, packet, plan),
            Fetch::EcgTransfer(receiver) => take_ecg_transfer(receiver, packet, plan),
            Fetch::Done => Ok(Taken::Unanswered(Fetch::Done)),
        }
    }
}

/// With nothing pending only the heart-rate list is worth reading.
fn take_size(packet: &Packet, plan: &Plan) -> Result<Taken, SessionError> {
    let Some(size) = answer(decode_sync_size(packet))? else {
        return Ok(Taken::Unanswered(Fetch::Size));
    };
    let next = if size == NOTHING_PENDING {
        plan.heart_rate_list_then(Fetch::Done)
    } else {
        plan.before_transfers()
    };
    Ok(answered_without_samples(next))
}

fn take_sync_check(packet: &Packet, plan: &Plan) -> Result<Taken, SessionError> {
    let Some(()) = answer(decode_sync_check(packet))? else {
        return Ok(Taken::Unanswered(Fetch::SyncCheck));
    };
    Ok(answered_without_samples(plan.transfer_from(0)))
}

/// The phone accepts a transfer only once its samples are read, so a stream it cannot read stays on the watch.
fn take_transfer(
    position: usize,
    mut receiver: HistoryReceiver,
    packet: &Packet,
    plan: &Plan,
) -> Result<Taken, SessionError> {
    let Some(stream) = answer(receiver.push(packet))?.flatten() else {
        return Ok(Taken::Unanswered(Fetch::Transfer { position, receiver }));
    };
    let samples = (plan.types[position].samples)(&stream, &plan.device, plan.offset)?;
    Ok(Taken::Answered {
        samples,
        ecg_recordings: Vec::new(),
        verdict: Some(sync_accepted_request()),
        next: plan.transfer_from(position + 1),
    })
}

fn take_heart_rate_list(
    next: Box<Fetch>,
    packet: &Packet,
    plan: &Plan,
) -> Result<Taken, SessionError> {
    let Some(values) = answer(decode_heart_rate_list(packet))? else {
        return Ok(Taken::Unanswered(Fetch::HeartRateList(next)));
    };
    Ok(Taken::Answered {
        samples: measured_heart_rate_samples(&values, plan.offset)?,
        ecg_recordings: Vec::new(),
        verdict: None,
        next: *next,
    })
}

/// 05/07 and 05/08 come framed; the stream between them comes raw, through `take_raw_stream`.
fn take_ecg_transfer(
    mut receiver: HistoryReceiver,
    packet: &Packet,
    plan: &Plan,
) -> Result<Taken, SessionError> {
    let Some(stream) = answer(receiver.push(packet))?.flatten() else {
        return Ok(Taken::Unanswered(Fetch::EcgTransfer(receiver)));
    };
    Ok(Taken::Answered {
        samples: Vec::new(),
        ecg_recordings: ecg_recordings(&decode_ecg_history(&stream)?, plan.offset)?,
        verdict: Some(sync_accepted_request()),
        next: Fetch::Done,
    })
}

fn answered_without_samples(next: Fetch) -> Taken {
    Taken::Answered {
        samples: Vec::new(),
        ecg_recordings: Vec::new(),
        verdict: None,
        next,
    }
}

fn steps(
    stream: &[u8],
    device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    let records = decode_step_history(stream, StepLayout::for_device(device))?;
    Ok(step_samples(&records, offset)?)
}

/// Feature 268 sends sleep as timed stage changes instead of 5-minute slots.
fn sleep(
    stream: &[u8],
    device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    if device.supports(Feature::TIMED_SLEEP) {
        let nights = decode_timed_sleep_history(stream, SleepDayStart::for_device(device))?;
        return Ok(sleep_change_samples(&nights, offset)?);
    }
    Ok(sleep_slot_samples(&decode_sleep_history(stream)?, offset)?)
}

fn heart_rate(
    stream: &[u8],
    _device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    Ok(heart_rate_samples(
        &decode_heart_rate_history(stream)?,
        offset,
    )?)
}

fn measured_heart_rate(
    stream: &[u8],
    _device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    Ok(measured_heart_rate_samples(
        &decode_measured_history(stream)?,
        offset,
    )?)
}

fn spo2(
    stream: &[u8],
    _device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    Ok(spo2_samples(&decode_spo2_history(stream)?, offset)?)
}

fn measured_spo2(
    stream: &[u8],
    _device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    Ok(measured_spo2_samples(
        &decode_measured_history(stream)?,
        offset,
    )?)
}

fn blood_pressure(
    stream: &[u8],
    _device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    Ok(blood_pressure_samples(
        &decode_blood_pressure_history(stream)?,
        offset,
    )?)
}

fn measured_blood_pressure(
    stream: &[u8],
    device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    let layout = MeasuredBloodPressureLayout::for_device(device);
    Ok(measured_blood_pressure_samples(
        &decode_measured_blood_pressure_history(stream, layout)?,
        offset,
    )?)
}

fn temperature(
    stream: &[u8],
    _device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    Ok(temperature_samples(
        &decode_temperature_history(stream)?,
        offset,
    )?)
}

fn measured_temperature(
    stream: &[u8],
    _device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    Ok(measured_temperature_samples(
        &decode_measured_temperature_history(stream)?,
        offset,
    )?)
}

fn respiration(
    stream: &[u8],
    _device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    Ok(respiration_samples(
        &decode_respiration_history(stream)?,
        offset,
    )?)
}

fn stress(
    stream: &[u8],
    _device: &DeviceInfo,
    offset: UtcOffset,
) -> Result<Vec<Sample>, SessionError> {
    Ok(stress_samples(&decode_stress_history(stream)?, offset)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fitcloud::Error;
    use crate::readings::{Measurement, SleepStage};
    use crate::time::UnixSeconds;

    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const PENDING: [u8; 4] = [0x00, 0x00, 0x01, 0x00];
    const NONE_PENDING: [u8; 4] = [0x00; 4];
    const TIMED_SLEEP: &str = "0002357d003c0000357d004602357d006403";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn packet(command: u8, key: u8, value: &[u8]) -> Packet {
        Packet {
            command,
            key,
            value: value.to_vec(),
        }
    }

    fn sync_with(features: &[Feature]) -> HistorySync {
        HistorySync::new(DeviceInfo::with_features(features), INDIA)
    }

    fn size(value: [u8; 4]) -> Packet {
        packet(0x05, 0x06, &value)
    }

    fn transfer(stream: &[u8]) -> [Packet; 3] {
        let total = u32::try_from(stream.len()).unwrap().to_be_bytes();
        [
            packet(0x05, 0x07, &total),
            packet(0x05, 0x30, stream),
            packet(0x05, 0x08, &total),
        ]
    }

    /// Answers every packet and keeps what the last one brought.
    fn answer_all(sync: &mut HistorySync, packets: &[Packet]) -> Result<Option<Answered>, String> {
        let mut last = Ok(None);
        for packet in packets {
            last = sync.take(packet).map_err(|error| error.to_string());
        }
        last
    }

    fn error_of(result: Result<Option<Answered>, SessionError>) -> Option<Error> {
        result.err()?.downcast_ref::<Error>().cloned()
    }

    #[test]
    fn pulls_every_type_its_features_allow_in_the_vendor_order() {
        let mut sync = sync_with(&[
            Feature::HEART_RATE_HISTORY,
            Feature::SPO2_HISTORY,
            Feature::BLOOD_PRESSURE_HISTORY,
            Feature::MEASURED_HISTORY,
            Feature::RESPIRATION_HISTORY,
            Feature::TEMPERATURE_HISTORY,
            Feature::STRESS_HISTORY,
        ]);
        let _ = sync.take(&size(PENDING));
        let mut asked = vec![sync.queries()];
        for _ in 0..12 {
            let _ = answer_all(&mut sync, &transfer(&[]));
            asked.push(sync.queries());
        }

        assert_eq!(
            asked,
            [1, 2, 3, 131, 4, 132, 5, 133, 6, 17, 145, 18]
                .map(|sync_type| hex(&format!("0500010001{sync_type:02x}")))
                .into_iter()
                .map(|query| vec![query])
                .chain([Vec::new()])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn accepts_the_last_transfer_and_stops_without_feature_540() {
        let mut sync = sync_with(&[]);
        let _ = sync.take(&size(PENDING));
        let _ = answer_all(&mut sync, &transfer(&[]));

        assert_eq!(
            answer_all(&mut sync, &transfer(&[])),
            Ok(Some(Answered {
                samples: Vec::new(),
                ecg_recordings: Vec::new(),
                packets: vec![hex("050020000100")],
            }))
        );
    }

    #[test]
    fn reads_only_the_heart_rate_list_when_nothing_is_pending() {
        let mut sync = sync_with(&[Feature::HEART_RATE_LIST]);

        assert_eq!(
            sync.take(&size(NONE_PENDING)).ok().flatten(),
            Some(Answered {
                samples: Vec::new(),
                ecg_recordings: Vec::new(),
                packets: vec![hex("0200e10000")],
            })
        );
    }

    #[test]
    fn finishes_when_nothing_is_pending_and_the_list_is_missing() {
        let mut sync = sync_with(&[]);
        let _ = sync.take(&size(NONE_PENDING));

        assert!(sync.is_done());
    }

    #[test]
    fn asks_an_ecg_watch_whether_the_sync_may_start() {
        let mut sync = sync_with(&[Feature::ECG]);

        assert_eq!(
            sync.take(&size(PENDING))
                .ok()
                .flatten()
                .map(|answered| answered.packets),
            Some(vec![hex("0200370000")])
        );
    }

    #[test]
    fn fails_when_the_watch_refuses_the_sync() {
        let mut sync = sync_with(&[Feature::ECG]);
        let _ = sync.take(&size(PENDING));

        assert_eq!(
            error_of(sync.take(&packet(0x02, 0x38, &[0x01, 0, 0, 0]))),
            Some(Error::Rejected { status: 1 })
        );
    }

    #[test]
    fn reads_timed_sleep_changes_with_feature_268() {
        let mut sync = sync_with(&[Feature::TIMED_SLEEP]);
        let _ = sync.take(&size(PENDING));
        let _ = answer_all(&mut sync, &transfer(&[]));
        let stage = |start, end, stage| Sample {
            start: UnixSeconds(start),
            end: UnixSeconds(end),
            measurement: Measurement::Sleep(stage),
        };

        assert_eq!(
            answer_all(&mut sync, &transfer(&hex(TIMED_SLEEP)))
                .map(|answered| answered.map(|answered| answered.samples)),
            Ok(Some(vec![
                stage(1_795_894_200, 1_795_894_800, SleepStage::Light),
                stage(1_795_894_800, 1_795_896_600, SleepStage::Awake),
            ]))
        );
    }

    #[test]
    fn fails_on_a_transfer_whose_total_does_not_match() {
        let mut sync = sync_with(&[]);
        let _ = sync.take(&size(PENDING));
        let [start, data, _] = transfer(&[]);
        let _ = answer_all(&mut sync, &[start, data]);

        assert_eq!(
            error_of(sync.take(&packet(0x05, 0x08, &[0, 0, 0, 1]))),
            Some(Error::TransferLengthMismatch {
                declared: 1,
                received: 0
            })
        );
    }

    const ECG_QUERY: &str = "050001000107";
    const ECG_STREAM: &str = "0003357d01fe000408000000ffff";

    /// A sync waiting for its last transfer, sleep, on a watch with `features`.
    fn awaiting_the_last_transfer(features: &[Feature]) -> HistorySync {
        let mut sync = sync_with(features);
        let _ = sync.take(&size(PENDING));
        let _ = sync.take(&packet(0x02, 0x38, &[0x00, 0, 0, 0]));
        let _ = answer_all(&mut sync, &transfer(&[]));
        sync
    }

    fn ecg_transfer_started() -> HistorySync {
        let mut sync = awaiting_the_last_transfer(&[Feature::ECG]);
        let _ = answer_all(&mut sync, &transfer(&[]));
        let _ = sync.take(&packet(0x05, 0x07, &[0, 0, 0, 14]));
        sync
    }

    #[test]
    fn asks_for_the_stored_ecg_once_the_last_transfer_is_accepted() {
        let mut sync = awaiting_the_last_transfer(&[Feature::ECG]);

        assert_eq!(
            answer_all(&mut sync, &transfer(&[]))
                .map(|answered| answered.map(|answered| answered.packets)),
            Ok(Some(vec![hex("050020000100"), hex(ECG_QUERY)]))
        );
    }

    #[test]
    fn asks_for_the_stored_ecg_after_the_heart_rate_list() {
        let mut sync = awaiting_the_last_transfer(&[Feature::ECG, Feature::HEART_RATE_LIST]);
        let _ = answer_all(&mut sync, &transfer(&[]));

        assert_eq!(
            sync.take(&packet(0x02, 0xE2, &[]))
                .ok()
                .flatten()
                .map(|answered| answered.packets),
            Some(vec![hex(ECG_QUERY)])
        );
    }

    #[test]
    fn skips_the_stored_ecg_when_nothing_is_pending() {
        let mut sync = sync_with(&[Feature::ECG, Feature::HEART_RATE_LIST]);
        let _ = sync.take(&size(NONE_PENDING));
        let _ = sync.take(&packet(0x02, 0xE2, &[]));

        assert!(sync.is_done());
    }

    #[test]
    fn waits_for_a_raw_stream_once_the_ecg_transfer_starts() {
        assert!(ecg_transfer_started().is_receiving_raw_stream());
    }

    #[test]
    fn waits_for_no_raw_stream_before_the_ecg_transfer_starts() {
        let mut sync = awaiting_the_last_transfer(&[Feature::ECG]);
        let _ = answer_all(&mut sync, &transfer(&[]));

        assert!(!sync.is_receiving_raw_stream());
    }

    #[test]
    fn turns_the_raw_ecg_stream_into_recordings_and_accepts_it() {
        let mut sync = ecg_transfer_started();
        let _ = sync.take_raw_stream(&hex(ECG_STREAM));

        assert_eq!(
            sync.take(&packet(0x05, 0x08, &[0, 0, 0, 14]))
                .ok()
                .flatten(),
            Some(Answered {
                samples: Vec::new(),
                ecg_recordings: vec![EcgRecording {
                    start: UnixSeconds(1_795_921_200),
                    sample_rate_hz: 250,
                    raw_samples: vec![2_048, 0, 65_535],
                    microvolts_per_unit: None,
                }],
                packets: vec![hex("050020000100")],
            })
        );
    }

    #[test]
    fn rejects_raw_stream_bytes_outside_the_ecg_transfer() {
        let mut sync = sync_with(&[Feature::ECG]);

        assert_eq!(
            sync.take_raw_stream(&[0x01]),
            Err(Error::TransferNotStarted)
        );
    }

    #[test]
    fn ignores_a_battery_push_during_a_transfer() {
        let mut sync = sync_with(&[]);
        let _ = sync.take(&size(PENDING));
        let battery_push = packet(0x02, 0xCA, &[0x01, 0xFF, 0x00, 0x01, 0x50]);

        assert_eq!(sync.take(&battery_push).ok(), Some(None));
    }
}
