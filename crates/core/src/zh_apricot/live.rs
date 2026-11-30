use super::Error;
use super::sewear::{command, reply_fields};
use crate::protobuf::{decode_fields, encode_bytes_field, encode_varint_field, find_varint};
use crate::readings::{Measurement, Sample};
use crate::session::{Clock, LiveMeasurement, LiveSettings, UnsupportedMeasurement};
use crate::time::UtcOffset;
use crate::zh_common::{
    BASIC_DATA_START, BASIC_DATA_STOP, ECG_END_MEASUREMENT, ECG_REQUEST_MEASUREMENT, EcgMessage,
    LiveEcg, Taken, basic_data_mode_message, ecg_command_field, nested, number, steps_sample,
};

const COMMAND_ID_FIELD: u32 = 1;
const PHONE_SEND_BASIC_DATA_REPORT: u64 = 164;
const REPORT_BASIC_DATA: u64 = 165;
const SET_REAL_TIME_HEART_RATE_SETTINGS: u64 = 731;
const REPORT_REAL_TIME_HEART_RATE_DATA: u64 = 733;
const ECG_COMMAND_SET: u64 = 100;
const ECG_RESPOND: u64 = 101;
const ECG_DATA_SEND: u64 = 102;

const MICRO_FUNCTION_FIELD: u32 = 12;
const SETTING_MENU_FIELD: u32 = 15;
const HEART_RATE_SETTINGS_FIELD: u32 = 38;
const HEART_RATE_DATA_FIELD: u32 = 39;
const SWITCH_FIELD: u32 = 1;
const HEART_RATE_VALUE_FIELD: u32 = 2;

/// One live measurement: heart rate, today's steps or an ECG.
pub(super) enum LiveStream {
    HeartRate(Clock),
    Steps { clock: Clock, offset: UtcOffset },
    Ecg(LiveEcg),
}

impl LiveStream {
    pub(super) fn new(
        live: LiveSettings,
        offset: UtcOffset,
    ) -> Result<Self, UnsupportedMeasurement> {
        match live.measurement {
            LiveMeasurement::HeartRate => Ok(LiveStream::HeartRate(live.clock)),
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
            LiveStream::HeartRate(_) => heart_rate_command(true),
            LiveStream::Steps { .. } => basic_data_command(BASIC_DATA_START),
            LiveStream::Ecg(_) => ecg_command(ECG_REQUEST_MEASUREMENT),
        }
    }

    pub(super) fn stop_command(&self) -> Vec<u8> {
        match self {
            LiveStream::HeartRate(_) => heart_rate_command(false),
            LiveStream::Steps { .. } => basic_data_command(BASIC_DATA_STOP),
            LiveStream::Ecg(_) => ecg_command(ECG_END_MEASUREMENT),
        }
    }

    /// Replies to other commands go by unread.
    pub(super) fn take(&mut self, sewear: &[u8]) -> Result<Taken, Error> {
        let id = find_varint(&decode_fields(sewear)?, COMMAND_ID_FIELD).unwrap_or(0);
        match (self, id) {
            (LiveStream::HeartRate(clock), REPORT_REAL_TIME_HEART_RATE_DATA) => {
                heart_rate_sample(sewear, *clock)
            }
            (LiveStream::Steps { clock, offset }, REPORT_BASIC_DATA) => {
                let fields = reply_fields(sewear, REPORT_BASIC_DATA)?;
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
    id: u64,
) -> Result<Taken, Error> {
    let fields = reply_fields(sewear, id)?;
    Ok(ecg.take(message, &fields)?)
}

/// The switch is all the facts give; the frequency and the automatic shutdown time stay unsent.
fn heart_rate_command(is_on: bool) -> Vec<u8> {
    let mut settings = Vec::new();
    encode_varint_field(SWITCH_FIELD, u64::from(is_on), &mut settings);
    let mut setting_menu = Vec::new();
    encode_bytes_field(HEART_RATE_SETTINGS_FIELD, &settings, &mut setting_menu);
    let mut sewear = command(SET_REAL_TIME_HEART_RATE_SETTINGS);
    encode_bytes_field(SETTING_MENU_FIELD, &setting_menu, &mut sewear);
    sewear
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

fn ecg_command(ecg_command: u64) -> Vec<u8> {
    let mut sewear = command(ECG_COMMAND_SET);
    sewear.extend(ecg_command_field(ecg_command));
    sewear
}

/// A zero is no reading: the facts state no range for a live heart rate.
fn heart_rate_sample(sewear: &[u8], clock: Clock) -> Result<Taken, Error> {
    let fields = reply_fields(sewear, REPORT_REAL_TIME_HEART_RATE_DATA)?;
    let setting_menu = nested(&fields, SETTING_MENU_FIELD, "setting_menu")?;
    let data = nested(
        &setting_menu,
        HEART_RATE_DATA_FIELD,
        "real_time_heart_rate_data",
    )?;
    let bpm: u8 = number(&data, HEART_RATE_VALUE_FIELD, "value")?;
    let now = clock();
    let samples = (bpm != 0)
        .then_some(Sample {
            start: now,
            end: now,
            measurement: Measurement::HeartRate { bpm },
        })
        .into_iter()
        .collect();
    Ok(Taken {
        samples,
        ..Taken::default()
    })
}
