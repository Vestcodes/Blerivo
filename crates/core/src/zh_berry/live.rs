use super::Error;
use super::sewear::{CommandId, command, command_id, reply_fields};
use crate::protobuf::{decode_fields, encode_bytes_field};
use crate::session::Clock;
use crate::session::{LiveMeasurement, LiveSettings, UnsupportedMeasurement};
use crate::time::UtcOffset;
use crate::zh_common::{
    BASIC_DATA_START, BASIC_DATA_STOP, EcgMessage, LiveEcg, Taken, basic_data_mode_message,
    steps_sample,
};

const MICRO_FUNCTION: u64 = 8;
const SPORTING: u64 = 5;
const PHONE_SEND_BASIC_DATA_REPORT: CommandId = CommandId::new(MICRO_FUNCTION, 4);
const REPORT_BASIC_DATA: CommandId = CommandId::new(MICRO_FUNCTION, 5);
const ECG_COMMAND_SET: CommandId = CommandId::new(SPORTING, 4);
const ECG_RESPOND: CommandId = CommandId::new(SPORTING, 5);
const ECG_DATA_SEND: CommandId = CommandId::new(SPORTING, 6);
const MICRO_FUNCTION_FIELD: u32 = 11;

/// One live measurement: today's steps or an ECG.
pub(super) enum LiveStream {
    Steps { clock: Clock, offset: UtcOffset },
    Ecg(LiveEcg),
}

impl LiveStream {
    pub(super) fn new(
        live: LiveSettings,
        offset: UtcOffset,
    ) -> Result<Self, UnsupportedMeasurement> {
        match live.measurement {
            LiveMeasurement::Activity => Ok(LiveStream::Steps {
                clock: live.clock,
                offset,
            }),
            LiveMeasurement::Ecg => Ok(LiveStream::Ecg(LiveEcg::new(live.clock))),
            unsupported => Err(UnsupportedMeasurement(unsupported)),
        }
    }

    pub(super) fn start_command(&self) -> Vec<u8> {
        match self {
            LiveStream::Steps { .. } => basic_data_command(BASIC_DATA_START),
            LiveStream::Ecg(_) => command(ECG_COMMAND_SET),
        }
    }

    /// The ECG stop is the start command again; the watch toggles on it.
    pub(super) fn stop_command(&self) -> Vec<u8> {
        match self {
            LiveStream::Steps { .. } => basic_data_command(BASIC_DATA_STOP),
            LiveStream::Ecg(_) => command(ECG_COMMAND_SET),
        }
    }

    /// Replies to other commands go by unread.
    pub(super) fn take(&mut self, sewear: &[u8]) -> Result<Taken, Error> {
        let id = command_id(&decode_fields(sewear)?);
        match (self, id) {
            (LiveStream::Steps { clock, offset }, REPORT_BASIC_DATA) => {
                let fields = reply_fields(sewear, id)?;
                Ok(steps_sample(
                    &fields,
                    MICRO_FUNCTION_FIELD,
                    *clock,
                    *offset,
                )?)
            }
            (LiveStream::Ecg(ecg), ECG_COMMAND_SET) => {
                ecg_take(ecg, EcgMessage::Answer, sewear, id)
            }
            (LiveStream::Ecg(ecg), ECG_RESPOND) => ecg_take(ecg, EcgMessage::State, sewear, id),
            (LiveStream::Ecg(ecg), ECG_DATA_SEND) => ecg_take(ecg, EcgMessage::Samples, sewear, id),
            _ => Ok(Taken::default()),
        }
    }
}

fn ecg_take(
    ecg: &mut LiveEcg,
    message: EcgMessage,
    sewear: &[u8],
    id: CommandId,
) -> Result<Taken, Error> {
    let fields = reply_fields(sewear, id)?;
    Ok(ecg.take(message, &fields)?)
}

fn basic_data_command(mode: u64) -> Vec<u8> {
    let mut sewear = command(PHONE_SEND_BASIC_DATA_REPORT);
    encode_bytes_field(
        MICRO_FUNCTION_FIELD,
        &basic_data_mode_message(mode),
        &mut sewear,
    );
    sewear
}
