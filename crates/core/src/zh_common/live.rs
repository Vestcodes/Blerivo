//! What live ZH sessions share: the basic-data report, the ECG measurement and the messages that carry them.

use super::{Error, big_endian_series, number};
use crate::protobuf::{
    Field, decode_fields, encode_bytes_field, encode_varint_field, find_bytes, find_varint,
};
use crate::readings::{EcgRecording, Measurement, Sample};
use crate::session::Clock;
use crate::time::{LocalDay, UnixSeconds, UtcOffset};

pub(crate) const ECG_SAMPLE_RATE_HZ: u16 = 250;
pub(crate) const BASIC_DATA_START: u64 = 0;
pub(crate) const BASIC_DATA_STOP: u64 = 1;
pub(crate) const ECG_REQUEST_MEASUREMENT: u64 = 0;
pub(crate) const ECG_END_MEASUREMENT: u64 = 3;

const BASIC_DATA_MODE_FIELD: u32 = 3;
const BASIC_DATA_FIELD: u32 = 4;
const STEPS_FIELD: u32 = 1;
const SPORTING_FIELD: u32 = 8;
const ECG_DATA_FIELD: u32 = 6;
const ECG_COMMAND_FIELD: u32 = 1;
const ECG_RESPOND_FIELD: u32 = 2;
const ECG_SAMPLES_FIELD: u32 = 5;
const ECG_START_MEASUREMENT: u64 = 1;
const ECG_ABNORMAL_END_MEASUREMENT: u64 = 2;
const ECG_MANUAL_END_MEASUREMENT: u64 = 4;
const ECG_RESPOND_OK: u64 = 0;
const LOCAL_MIDNIGHT: u32 = 0;

/// What one watch message adds to a live session.
#[derive(Debug, Default)]
pub(crate) struct Taken {
    pub(crate) samples: Vec<Sample>,
    pub(crate) ecg_recordings: Vec<EcgRecording>,
    /// The watch ended the measurement.
    pub(crate) is_ended: bool,
}

/// `SEMicroFunction` with the basic-data report switched on or off.
pub(crate) fn basic_data_mode_message(mode: u64) -> Vec<u8> {
    let mut micro_function = Vec::new();
    encode_varint_field(BASIC_DATA_MODE_FIELD, mode, &mut micro_function);
    micro_function
}

/// The `SESporting` field of a SEWear that carries an ECG command.
pub(crate) fn ecg_command_field(ecg_command: u64) -> Vec<u8> {
    let mut ecg_data = Vec::new();
    encode_varint_field(ECG_COMMAND_FIELD, ecg_command, &mut ecg_data);
    let mut sporting = Vec::new();
    encode_bytes_field(ECG_DATA_FIELD, &ecg_data, &mut sporting);
    let mut field = Vec::new();
    encode_bytes_field(SPORTING_FIELD, &sporting, &mut field);
    field
}

/// The report's totals are today's, so the steps span local midnight to now. A report without totals adds nothing.
pub(crate) fn steps_sample(
    sewear: &[Field<'_>],
    micro_function_field: u32,
    clock: Clock,
    offset: UtcOffset,
) -> Result<Taken, Error> {
    let micro_function =
        decode_fields(find_bytes(sewear, micro_function_field).unwrap_or_default())?;
    let Some(basic_data) = find_bytes(&micro_function, BASIC_DATA_FIELD) else {
        return Ok(Taken::default());
    };
    let basic_data = decode_fields(basic_data)?;
    let steps: u32 = number(&basic_data, STEPS_FIELD, "steps")?;
    let now = clock();
    let midnight = LocalDay::containing(now, offset)
        .instant(LOCAL_MIDNIGHT)
        .ok_or(Error::ValueOutOfRange {
            field: "steps",
            value: u64::from(now.0),
        })?;
    Ok(Taken {
        samples: vec![Sample {
            start: midnight,
            end: now,
            measurement: Measurement::StepCount(steps),
        }],
        ..Taken::default()
    })
}

/// The three messages of a live ECG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EcgMessage {
    /// The watch's answer to the request.
    Answer,
    /// The watch's own start or end.
    State,
    Samples,
}

/// A live ECG: the watch answers the request, announces the start, streams samples and announces the end.
pub(crate) struct LiveEcg {
    clock: Clock,
    start: Option<UnixSeconds>,
    is_measuring: bool,
}

impl LiveEcg {
    pub(crate) fn new(clock: Clock) -> Self {
        LiveEcg {
            clock,
            start: None,
            is_measuring: false,
        }
    }

    pub(crate) fn take(
        &mut self,
        message: EcgMessage,
        sewear: &[Field<'_>],
    ) -> Result<Taken, Error> {
        let ecg_data = ecg_data(sewear)?;
        match message {
            EcgMessage::Answer => Self::check_answer(&ecg_data),
            EcgMessage::State => Ok(self.take_state(&ecg_data)),
            EcgMessage::Samples => self.take_samples(&ecg_data),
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
        let raw_samples: Vec<i32> = big_endian_series(ecg_data, ECG_SAMPLES_FIELD, "ecg_data")?
            .into_iter()
            .map(|sample| i32::from(sample.cast_signed()))
            .collect();
        if raw_samples.is_empty() {
            return Ok(Taken::default());
        }
        let recording = EcgRecording {
            start: *self.start.get_or_insert_with(self.clock),
            sample_rate_hz: ECG_SAMPLE_RATE_HZ,
            raw_samples,
            microvolts_per_unit: None,
        };
        Ok(Taken {
            ecg_recordings: vec![recording],
            ..Taken::default()
        })
    }
}

/// An absent message is the default one, as in proto3: an OK answer has nothing else to say.
fn ecg_data<'a>(sewear: &[Field<'a>]) -> Result<Vec<Field<'a>>, Error> {
    let sporting = decode_fields(find_bytes(sewear, SPORTING_FIELD).unwrap_or_default())?;
    Ok(decode_fields(
        find_bytes(&sporting, ECG_DATA_FIELD).unwrap_or_default(),
    )?)
}
