use super::{Error, Frame, encode_frame};
use crate::readings::{InstantOutOfRange, Measurement, Sample, joules_from_kilocalorie_parts};
use crate::session::{LiveMeasurement, SessionError, UnsupportedMeasurement};
use crate::time::{LocalDay, UnixSeconds, UtcOffset};

const CONTROL_CLASS: u8 = 0x01;
const HEART_RATE_CONTROL: u8 = 0x85;
const BLOOD_PRESSURE_CONTROL: u8 = 0x8A;
const TEMPERATURE_CONTROL: u8 = 0x1B;
const LIVE_STEPS_CONTROL: u8 = 0x93;
const START: u8 = 1;
const STOP: u8 = 2;
const REPLY_BIT: u8 = 0x80;
const LIVE_CLASS: u8 = 0x06;
const LIVE_VITALS: u8 = 0x80;
const LIVE_STEPS: u8 = 0x81;
const HEART_RATE_OFFSET: usize = 0;
const DIASTOLIC_OFFSET: usize = 1;
const SYSTOLIC_OFFSET: usize = 2;
const NO_DATA: u8 = 0xFF;
const NO_VALUE: u8 = 0;
const TEMPERATURE_OFFSET: usize = 4;
const TEMPERATURE_SIZE: usize = 2;
const STEPS_LENGTH: usize = 4;
const FLOAT_SIZE: usize = 4;
const DISTANCE_OFFSET: usize = 4;
const CALORIES_OFFSET: usize = 8;
/// The vendor parser drops a step update at or above this count.
const LARGEST_STEP_COUNT: u32 = 70_000;
const HUNDREDTHS_PER_KILOCALORIE: u32 = 100;

/// What a live session starts: the control command, and where its readings come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveChannel {
    HeartRate,
    BloodPressure,
    SkinTemperature,
    Activity,
}

impl TryFrom<LiveMeasurement> for LiveChannel {
    type Error = UnsupportedMeasurement;

    fn try_from(measurement: LiveMeasurement) -> Result<Self, UnsupportedMeasurement> {
        match measurement {
            LiveMeasurement::HeartRate => Ok(LiveChannel::HeartRate),
            LiveMeasurement::BloodPressure => Ok(LiveChannel::BloodPressure),
            LiveMeasurement::SkinTemperature => Ok(LiveChannel::SkinTemperature),
            LiveMeasurement::Activity => Ok(LiveChannel::Activity),
            unsupported => Err(UnsupportedMeasurement(unsupported)),
        }
    }
}

/// The instant a reading arrives and the offset that places it in the local day.
#[derive(Debug, Clone, Copy)]
pub(super) struct LiveMoment {
    pub(super) now: UnixSeconds,
    pub(super) offset: UtcOffset,
}

impl LiveChannel {
    pub(super) fn start_request(self) -> Vec<u8> {
        self.control_request(START)
    }

    pub(super) fn stop_request(self) -> Vec<u8> {
        self.control_request(STOP)
    }

    /// The temperature control answers with a reading, so only the other controls have an ack to check.
    pub(super) fn is_start_ack(self, frame: &Frame) -> bool {
        self != LiveChannel::SkinTemperature && self.is_control_reply(frame)
    }

    pub(super) fn is_stop_reply(self, frame: &Frame) -> bool {
        self.is_control_reply(frame)
    }

    /// Frames that are not this channel's readings give none.
    pub(super) fn samples(
        self,
        frame: &Frame,
        moment: LiveMoment,
    ) -> Result<Vec<Sample>, SessionError> {
        let instant = |measurement| Sample {
            start: moment.now,
            end: moment.now,
            measurement,
        };
        let samples = match (self, frame.class, frame.command) {
            (LiveChannel::HeartRate, LIVE_CLASS, LIVE_VITALS) => heart_rate(&frame.payload)
                .map(instant)
                .into_iter()
                .collect(),
            (LiveChannel::BloodPressure, LIVE_CLASS, LIVE_VITALS) => blood_pressure(&frame.payload)
                .map(instant)
                .into_iter()
                .collect(),
            (LiveChannel::SkinTemperature, class, TEMPERATURE_CONTROL)
                if class == CONTROL_CLASS | REPLY_BIT =>
            {
                vec![instant(skin_temperature(&frame.payload)?)]
            }
            (LiveChannel::Activity, LIVE_CLASS, LIVE_STEPS) => day_totals(&frame.payload, moment)?,
            _ => Vec::new(),
        };
        Ok(samples)
    }

    fn control_request(self, action: u8) -> Vec<u8> {
        encode_frame(CONTROL_CLASS, self.control_command(), &[action])
            .expect("a one-byte payload always fits a frame")
    }

    fn control_command(self) -> u8 {
        match self {
            LiveChannel::HeartRate => HEART_RATE_CONTROL,
            LiveChannel::BloodPressure => BLOOD_PRESSURE_CONTROL,
            LiveChannel::SkinTemperature => TEMPERATURE_CONTROL,
            LiveChannel::Activity => LIVE_STEPS_CONTROL,
        }
    }

    fn is_control_reply(self, frame: &Frame) -> bool {
        frame.answers(&[CONTROL_CLASS, self.control_command()])
    }
}

/// Live vitals: heart rate, diastolic, systolic, then two bytes the facts leave open; 0 and FF are no reading.
fn heart_rate(payload: &[u8]) -> Option<Measurement> {
    payload
        .get(HEART_RATE_OFFSET)
        .copied()
        .filter(|&bpm| has_value(bpm))
        .map(|bpm| Measurement::HeartRate { bpm })
}

fn blood_pressure(payload: &[u8]) -> Option<Measurement> {
    let diastolic = payload
        .get(DIASTOLIC_OFFSET)
        .copied()
        .filter(|&mmhg| has_value(mmhg))?;
    let systolic = payload
        .get(SYSTOLIC_OFFSET)
        .copied()
        .filter(|&mmhg| has_value(mmhg))?;
    Some(Measurement::BloodPressure {
        systolic_mmhg: u16::from(systolic),
        diastolic_mmhg: u16::from(diastolic),
    })
}

fn has_value(byte: u8) -> bool {
    byte != NO_VALUE && byte != NO_DATA
}

/// A timestamp, then the temperature as u16 little-endian in tenths of a degree; the reading is dated by the clock.
fn skin_temperature(payload: &[u8]) -> Result<Measurement, Error> {
    let deci_celsius = payload
        .get(TEMPERATURE_OFFSET..TEMPERATURE_OFFSET + TEMPERATURE_SIZE)
        .and_then(<[u8]>::first_chunk)
        .map(|&bytes| u16::from_le_bytes(bytes))
        .ok_or(Error::PayloadTooShort {
            length: payload.len(),
            minimum: TEMPERATURE_OFFSET + TEMPERATURE_SIZE,
        })?;
    Ok(Measurement::SkinTemperature { deci_celsius })
}

/// Steps as u32 little-endian, then metres and kilocalories as f32 little-endian when the frame has 16 bytes.
/// The totals run from local midnight to now; a zero distance or energy gives none.
fn day_totals(payload: &[u8], moment: LiveMoment) -> Result<Vec<Sample>, SessionError> {
    let steps = payload
        .first_chunk()
        .map(|&bytes| u32::from_le_bytes(bytes))
        .ok_or(Error::PayloadTooShort {
            length: payload.len(),
            minimum: STEPS_LENGTH,
        })?;
    if steps >= LARGEST_STEP_COUNT {
        return Ok(Vec::new());
    }
    let midnight = LocalDay::containing(moment.now, moment.offset)
        .instant(0)
        .ok_or(InstantOutOfRange)?;
    let totals = std::iter::once(Measurement::StepCount(steps))
        .chain(distance(payload))
        .chain(energy(payload));
    Ok(totals
        .map(|measurement| Sample {
            start: midnight,
            end: moment.now,
            measurement,
        })
        .collect())
}

fn distance(payload: &[u8]) -> Option<Measurement> {
    let meters = float_at(payload, DISTANCE_OFFSET)? as u32;
    (meters > 0).then_some(Measurement::Distance { meters })
}

fn energy(payload: &[u8]) -> Option<Measurement> {
    let kilocalories = float_at(payload, CALORIES_OFFSET)?;
    let hundredths = (kilocalories * HUNDREDTHS_PER_KILOCALORIE as f32).round() as u32;
    (hundredths > 0).then(|| Measurement::ActiveEnergy {
        joules: joules_from_kilocalorie_parts(hundredths, HUNDREDTHS_PER_KILOCALORIE),
    })
}

fn float_at(payload: &[u8], offset: usize) -> Option<f32> {
    payload
        .get(offset..offset + FLOAT_SIZE)
        .and_then(<[u8]>::first_chunk)
        .map(|&bytes| f32::from_le_bytes(bytes))
        .filter(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOMENT: LiveMoment = LiveMoment {
        now: UnixSeconds(1_796_000_000),
        offset: UtcOffset { minutes: 330 },
    };
    const MIDNIGHT: UnixSeconds = UnixSeconds(1_795_977_000);

    fn frame(class: u8, command: u8, payload: &[u8]) -> Frame {
        Frame {
            class,
            command,
            payload: payload.to_vec(),
        }
    }

    fn live_vitals(payload: &[u8]) -> Frame {
        frame(LIVE_CLASS, LIVE_VITALS, payload)
    }

    fn live_steps(payload: &[u8]) -> Frame {
        frame(LIVE_CLASS, LIVE_STEPS, payload)
    }

    fn measurements(channel: LiveChannel, frame: &Frame) -> Vec<Measurement> {
        channel
            .samples(frame, MOMENT)
            .unwrap_or_default()
            .into_iter()
            .map(|sample| sample.measurement)
            .collect()
    }

    #[test]
    fn starts_a_live_heart_rate_with_class_01_command_85() {
        assert_eq!(
            LiveChannel::HeartRate.start_request(),
            vec![0x01, 0x85, 0x05, 0x00, 0x01]
        );
    }

    #[test]
    fn stops_a_live_heart_rate_with_action_2() {
        assert_eq!(
            LiveChannel::HeartRate.stop_request(),
            vec![0x01, 0x85, 0x05, 0x00, 0x02]
        );
    }

    #[test]
    fn controls_blood_pressure_with_command_8a() {
        assert_eq!(
            LiveChannel::BloodPressure.start_request(),
            vec![0x01, 0x8A, 0x05, 0x00, 0x01]
        );
    }

    #[test]
    fn controls_live_steps_with_command_93() {
        assert_eq!(
            LiveChannel::Activity.start_request(),
            vec![0x01, 0x93, 0x05, 0x00, 0x01]
        );
    }

    #[test]
    fn controls_the_skin_temperature_with_command_1b() {
        assert_eq!(
            LiveChannel::SkinTemperature.start_request(),
            vec![0x01, 0x1B, 0x05, 0x00, 0x01]
        );
    }

    #[test]
    fn has_no_live_channel_for_oxygen_saturation() {
        assert_eq!(
            LiveChannel::try_from(LiveMeasurement::OxygenSaturation),
            Err(UnsupportedMeasurement(LiveMeasurement::OxygenSaturation))
        );
    }

    #[test]
    fn has_no_live_channel_for_stress() {
        assert_eq!(
            LiveChannel::try_from(LiveMeasurement::Stress),
            Err(UnsupportedMeasurement(LiveMeasurement::Stress))
        );
    }

    #[test]
    fn reads_the_heart_rate_from_the_first_live_vitals_byte() {
        assert_eq!(
            measurements(LiveChannel::HeartRate, &live_vitals(&[72, 255, 255, 0, 0])),
            vec![Measurement::HeartRate { bpm: 72 }]
        );
    }

    #[test]
    fn skips_a_live_heart_rate_of_ff() {
        assert_eq!(
            measurements(LiveChannel::HeartRate, &live_vitals(&[255, 80, 120, 0, 0])),
            Vec::new()
        );
    }

    #[test]
    fn skips_a_live_heart_rate_of_zero() {
        assert_eq!(
            measurements(LiveChannel::HeartRate, &live_vitals(&[0, 80, 120, 0, 0])),
            Vec::new()
        );
    }

    #[test]
    fn reads_diastolic_before_systolic() {
        assert_eq!(
            measurements(
                LiveChannel::BloodPressure,
                &live_vitals(&[72, 80, 120, 0, 0])
            ),
            vec![Measurement::BloodPressure {
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            }]
        );
    }

    #[test]
    fn skips_a_blood_pressure_of_ff() {
        assert_eq!(
            measurements(
                LiveChannel::BloodPressure,
                &live_vitals(&[72, 255, 255, 0, 0])
            ),
            Vec::new()
        );
    }

    #[test]
    fn skips_a_blood_pressure_with_a_zero() {
        assert_eq!(
            measurements(LiveChannel::BloodPressure, &live_vitals(&[72, 80, 0, 0, 0])),
            Vec::new()
        );
    }

    #[test]
    fn gives_a_heart_rate_channel_no_step_update() {
        assert_eq!(
            measurements(LiveChannel::HeartRate, &live_steps(&[0xD2, 0x04, 0, 0])),
            Vec::new()
        );
    }

    #[test]
    fn reads_the_skin_temperature_in_tenths_of_a_degree() {
        let reply = frame(0x81, 0x1B, &[0, 0, 0, 0, 0x5F, 0x01]);

        assert_eq!(
            measurements(LiveChannel::SkinTemperature, &reply),
            vec![Measurement::SkinTemperature { deci_celsius: 351 }]
        );
    }

    #[test]
    fn dates_a_skin_temperature_by_the_clock_not_the_watch_timestamp() {
        let reply = frame(0x81, 0x1B, &[1, 2, 3, 4, 0x5F, 0x01]);

        assert_eq!(
            LiveChannel::SkinTemperature
                .samples(&reply, MOMENT)
                .map(|samples| (samples[0].start, samples[0].end))
                .ok(),
            Some((MOMENT.now, MOMENT.now))
        );
    }

    #[test]
    fn rejects_a_skin_temperature_without_its_value() {
        let reply = frame(0x81, 0x1B, &[0, 0, 0, 0]);

        assert_eq!(
            LiveChannel::SkinTemperature
                .samples(&reply, MOMENT)
                .err()
                .and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::PayloadTooShort {
                length: 4,
                minimum: 6
            })
        );
    }

    #[test]
    fn expects_no_start_ack_from_the_temperature_control() {
        let reply = frame(0x81, 0x1B, &[0, 0, 0, 0, 0x5F, 0x01]);

        assert!(!LiveChannel::SkinTemperature.is_start_ack(&reply));
    }

    #[test]
    fn takes_the_heart_rate_control_reply_as_its_start_ack() {
        assert!(LiveChannel::HeartRate.is_start_ack(&frame(0x81, 0x85, &[1])));
    }

    const STEPS_1234: [u8; 4] = [0xD2, 0x04, 0x00, 0x00];
    const METRES_900: [u8; 4] = [0x00, 0x00, 0x61, 0x44];
    const KILOCALORIES_50_25: [u8; 4] = [0x00, 0x00, 0x49, 0x42];

    fn totals(steps: [u8; 4], distance: [u8; 4], calories: [u8; 4]) -> Frame {
        live_steps(&[steps, distance, calories].concat())
    }

    #[test]
    fn spans_the_day_totals_from_local_midnight_to_now() {
        let samples = LiveChannel::Activity.samples(&live_steps(&STEPS_1234), MOMENT);

        assert_eq!(
            samples
                .map(|samples| (samples[0].start, samples[0].end))
                .ok(),
            Some((MIDNIGHT, MOMENT.now))
        );
    }

    #[test]
    fn reads_steps_from_the_first_four_bytes() {
        assert_eq!(
            measurements(LiveChannel::Activity, &live_steps(&STEPS_1234)),
            vec![Measurement::StepCount(1_234)]
        );
    }

    #[test]
    fn reads_distance_in_metres_and_energy_in_joules_from_a_16_byte_frame() {
        assert_eq!(
            measurements(
                LiveChannel::Activity,
                &totals(STEPS_1234, METRES_900, KILOCALORIES_50_25)
            ),
            vec![
                Measurement::StepCount(1_234),
                Measurement::Distance { meters: 900 },
                Measurement::ActiveEnergy { joules: 210_246 },
            ]
        );
    }

    #[test]
    fn skips_a_zero_distance_and_energy() {
        assert_eq!(
            measurements(LiveChannel::Activity, &totals(STEPS_1234, [0; 4], [0; 4])),
            vec![Measurement::StepCount(1_234)]
        );
    }

    #[test]
    fn drops_a_step_update_of_70000_or_more() {
        assert_eq!(
            measurements(
                LiveChannel::Activity,
                &live_steps(&70_000_u32.to_le_bytes())
            ),
            Vec::new()
        );
    }

    #[test]
    fn rejects_a_step_update_without_the_step_count() {
        assert_eq!(
            LiveChannel::Activity
                .samples(&live_steps(&[1, 2]), MOMENT)
                .err()
                .and_then(|error| error.downcast_ref::<Error>().cloned()),
            Some(Error::PayloadTooShort {
                length: 2,
                minimum: 4
            })
        );
    }
}
