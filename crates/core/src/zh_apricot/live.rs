use super::Error;
use super::ecg::{SAMPLE_RATE_HZ, ecg_samples};
use super::sewear::{command, reply_fields};
use crate::protobuf::{
    Field, decode_fields, encode_bytes_field, encode_varint_field, find_bytes, find_varint,
};
use crate::readings::{EcgRecording, Measurement, Sample};
use crate::session::{Clock, LiveMeasurement, LiveSettings, UnsupportedMeasurement};
use crate::time::{LocalDay, UnixSeconds, UtcOffset};
use crate::zh_common::{nested, number};

const COMMAND_ID_FIELD: u32 = 1;
const PHONE_SEND_BASIC_DATA_REPORT: u64 = 164;
const REPORT_BASIC_DATA: u64 = 165;
const SET_REAL_TIME_HEART_RATE_SETTINGS: u64 = 731;
const REPORT_REAL_TIME_HEART_RATE_DATA: u64 = 733;
const ECG_COMMAND_SET: u64 = 100;
const ECG_RESPOND: u64 = 101;
const ECG_DATA_SEND: u64 = 102;

const MICRO_FUNCTION_FIELD: u32 = 12;
const BASIC_DATA_MODE_FIELD: u32 = 3;
const BASIC_DATA_FIELD: u32 = 4;
const STEPS_FIELD: u32 = 1;
const BASIC_DATA_START: u64 = 0;
const BASIC_DATA_STOP: u64 = 1;

const SETTING_MENU_FIELD: u32 = 15;
const HEART_RATE_SETTINGS_FIELD: u32 = 38;
const HEART_RATE_DATA_FIELD: u32 = 39;
const SWITCH_FIELD: u32 = 1;
const HEART_RATE_VALUE_FIELD: u32 = 2;

const SPORTING_FIELD: u32 = 8;
const ECG_DATA_FIELD: u32 = 6;
const ECG_COMMAND_FIELD: u32 = 1;
const ECG_RESPOND_FIELD: u32 = 2;
const ECG_SAMPLES_FIELD: u32 = 5;
const ECG_REQUEST_MEASUREMENT: u64 = 0;
const ECG_START_MEASUREMENT: u64 = 1;
const ECG_ABNORMAL_END_MEASUREMENT: u64 = 2;
const ECG_END_MEASUREMENT: u64 = 3;
const ECG_MANUAL_END_MEASUREMENT: u64 = 4;
const ECG_RESPOND_OK: u64 = 0;
const LOCAL_MIDNIGHT: u32 = 0;

/// What one watch message adds to a live session.
#[derive(Debug, Default)]
pub(super) struct Taken {
    pub(super) samples: Vec<Sample>,
    pub(super) ecg_recordings: Vec<EcgRecording>,
    /// The watch ended the measurement; the phone still sends its own end.
    pub(super) is_ended: bool,
}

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
                steps_sample(sewear, *clock, *offset)
            }
            (LiveStream::Ecg(ecg), ECG_COMMAND_SET | ECG_RESPOND | ECG_DATA_SEND) => {
                ecg.take(sewear, id)
            }
            _ => Ok(Taken::default()),
        }
    }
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
    let mut micro_function = Vec::new();
    encode_varint_field(BASIC_DATA_MODE_FIELD, mode, &mut micro_function);
    let mut sewear = command(PHONE_SEND_BASIC_DATA_REPORT);
    encode_bytes_field(MICRO_FUNCTION_FIELD, &micro_function, &mut sewear);
    sewear
}

fn ecg_command(ecg_command: u64) -> Vec<u8> {
    let mut ecg_data = Vec::new();
    encode_varint_field(ECG_COMMAND_FIELD, ecg_command, &mut ecg_data);
    let mut sporting = Vec::new();
    encode_bytes_field(ECG_DATA_FIELD, &ecg_data, &mut sporting);
    let mut sewear = command(ECG_COMMAND_SET);
    encode_bytes_field(SPORTING_FIELD, &sporting, &mut sewear);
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

/// The report's totals are today's, so the steps span local midnight to now.
fn steps_sample(sewear: &[u8], clock: Clock, offset: UtcOffset) -> Result<Taken, Error> {
    let fields = reply_fields(sewear, REPORT_BASIC_DATA)?;
    let micro_function = nested(&fields, MICRO_FUNCTION_FIELD, "micro_function")?;
    let basic_data = nested(&micro_function, BASIC_DATA_FIELD, "basic_data")?;
    let steps: u32 = number(&basic_data, STEPS_FIELD, "steps")?;
    let now = clock();
    let midnight = LocalDay::containing(now, offset)
        .instant(LOCAL_MIDNIGHT)
        .ok_or(Error::RecordTimeOutOfRange)?;
    Ok(Taken {
        samples: vec![Sample {
            start: midnight,
            end: now,
            measurement: Measurement::StepCount(steps),
        }],
        ..Taken::default()
    })
}

/// An absent message is the default one, as in proto3: an OK answer has nothing else to say.
fn ecg_data<'a>(fields: &[Field<'a>]) -> Result<Vec<Field<'a>>, Error> {
    let sporting = decode_fields(find_bytes(fields, SPORTING_FIELD).unwrap_or_default())?;
    Ok(decode_fields(
        find_bytes(&sporting, ECG_DATA_FIELD).unwrap_or_default(),
    )?)
}

/// A live ECG: the watch answers the request, announces the start, streams samples and announces the end.
pub(super) struct LiveEcg {
    clock: Clock,
    start: Option<UnixSeconds>,
    is_measuring: bool,
}

impl LiveEcg {
    fn new(clock: Clock) -> Self {
        LiveEcg {
            clock,
            start: None,
            is_measuring: false,
        }
    }

    fn take(&mut self, sewear: &[u8], id: u64) -> Result<Taken, Error> {
        let fields = reply_fields(sewear, id)?;
        let ecg_data = ecg_data(&fields)?;
        match id {
            ECG_COMMAND_SET => Self::check_answer(&ecg_data),
            ECG_RESPOND => Ok(self.take_state(&ecg_data)),
            _ => self.take_samples(&ecg_data),
        }
    }

    fn check_answer(ecg_data: &[Field<'_>]) -> Result<Taken, Error> {
        match find_varint(ecg_data, ECG_RESPOND_FIELD).unwrap_or(ECG_RESPOND_OK) {
            ECG_RESPOND_OK => Ok(Taken::default()),
            respond => Err(Error::EcgRefused { respond }),
        }
    }

    fn take_state(&mut self, ecg_data: &[Field<'_>]) -> Taken {
        let state = find_varint(ecg_data, ECG_COMMAND_FIELD).unwrap_or(ECG_REQUEST_MEASUREMENT);
        self.is_measuring = state == ECG_START_MEASUREMENT;
        Taken {
            is_ended: matches!(
                state,
                ECG_ABNORMAL_END_MEASUREMENT | ECG_END_MEASUREMENT | ECG_MANUAL_END_MEASUREMENT
            ),
            ..Taken::default()
        }
    }

    /// One notification's samples; every piece carries the start of the recording.
    fn take_samples(&mut self, ecg_data: &[Field<'_>]) -> Result<Taken, Error> {
        if !self.is_measuring {
            return Ok(Taken::default());
        }
        let raw_samples: Vec<i32> = ecg_samples(ecg_data, ECG_SAMPLES_FIELD)?
            .into_iter()
            .map(i32::from)
            .collect();
        if raw_samples.is_empty() {
            return Ok(Taken::default());
        }
        let recording = EcgRecording {
            start: *self.start.get_or_insert_with(self.clock),
            sample_rate_hz: SAMPLE_RATE_HZ,
            raw_samples,
            microvolts_per_unit: None,
        };
        Ok(Taken {
            ecg_recordings: vec![recording],
            ..Taken::default()
        })
    }
}
