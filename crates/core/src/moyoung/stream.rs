use std::ops::RangeInclusive;

use super::blood_pressure::{
    BLOOD_PRESSURE_COMMAND, blood_pressure_start, blood_pressure_stop, decode_blood_pressure_result,
};
use super::ecg::{EcgFrontEnd, ecg_recording, ecg_start_command, ecg_stop_command, is_ecg_status};
use super::live::{
    DYNAMIC_HEART_RATE_COMMAND, DynamicHeartRateReply, decode_dynamic_heart_rate,
    dynamic_heart_rate_start, dynamic_heart_rate_stop,
};
use super::spo2::{
    SPO2_COMMAND, decode_spo2_result, spo2_measurement_start, spo2_measurement_stop,
};
use super::steps::decode_today_activity;
use super::temperature::{
    TEMPERATURE_COMMAND, TemperatureReply, decode_temperature_reply, temperature_measurement_start,
    temperature_measurement_stop,
};
use super::vitals::{
    HIGHEST_HRV_MILLISECONDS, LOWEST_HRV_MILLISECONDS, VITALS_COMMAND, Vital, VitalContent,
    VitalReply, decode_vital_reply, vital_measurement_start, vital_measurement_stop,
};
use super::{Error, Frame};
use crate::readings::{
    EcgRecording, InstantOutOfRange, Measurement, Sample, blood_pressure_reading,
};
use crate::session::{Clock, LiveMeasurement, SessionError, UnsupportedMeasurement};
use crate::time::{LocalDay, UnixSeconds, UtcOffset};

/// The facts keep a live stress only from 1 to 99, a narrower range than the history's.
const LIVE_STRESS_SCORES: RangeInclusive<u8> = 1..=99;
const HRV_MILLISECONDS: RangeInclusive<u8> = LOWEST_HRV_MILLISECONDS..=HIGHEST_HRV_MILLISECONDS;

/// What a live session streams, and so which command starts it and which frames carry its readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveChannel {
    HeartRate,
    OxygenSaturation,
    BloodPressure,
    Stress,
    HeartRateVariability,
    SkinTemperature,
    Ecg(EcgFrontEnd),
    Activity,
}

impl LiveChannel {
    /// The ECG needs the chip, which sets the sample width.
    pub(super) fn for_measurement(
        measurement: LiveMeasurement,
        ecg_front_end: Option<EcgFrontEnd>,
    ) -> Result<Self, UnsupportedMeasurement> {
        match (measurement, ecg_front_end) {
            (LiveMeasurement::HeartRate, _) => Ok(LiveChannel::HeartRate),
            (LiveMeasurement::OxygenSaturation, _) => Ok(LiveChannel::OxygenSaturation),
            (LiveMeasurement::BloodPressure, _) => Ok(LiveChannel::BloodPressure),
            (LiveMeasurement::Stress, _) => Ok(LiveChannel::Stress),
            (LiveMeasurement::HeartRateVariability, _) => Ok(LiveChannel::HeartRateVariability),
            (LiveMeasurement::SkinTemperature, _) => Ok(LiveChannel::SkinTemperature),
            (LiveMeasurement::Ecg, Some(front_end)) => Ok(LiveChannel::Ecg(front_end)),
            (LiveMeasurement::Activity, _) => Ok(LiveChannel::Activity),
            (unsupported, _) => Err(UnsupportedMeasurement(unsupported)),
        }
    }

    /// The day's totals need no command: the watch notifies them on their own characteristic.
    pub(super) fn start_command(self) -> Option<Vec<u8>> {
        match self {
            LiveChannel::HeartRate => Some(dynamic_heart_rate_start()),
            LiveChannel::OxygenSaturation => Some(spo2_measurement_start()),
            LiveChannel::BloodPressure => Some(blood_pressure_start()),
            LiveChannel::Stress => Some(vital_measurement_start(Vital::Stress)),
            LiveChannel::HeartRateVariability => Some(vital_measurement_start(Vital::Hrv)),
            LiveChannel::SkinTemperature => Some(temperature_measurement_start()),
            LiveChannel::Ecg(_) => Some(ecg_start_command()),
            LiveChannel::Activity => None,
        }
    }

    pub(super) fn stop_command(self) -> Option<Vec<u8>> {
        match self {
            LiveChannel::HeartRate => Some(dynamic_heart_rate_stop()),
            LiveChannel::OxygenSaturation => Some(spo2_measurement_stop()),
            LiveChannel::BloodPressure => Some(blood_pressure_stop()),
            LiveChannel::Stress => Some(vital_measurement_stop(Vital::Stress)),
            LiveChannel::HeartRateVariability => Some(vital_measurement_stop(Vital::Hrv)),
            LiveChannel::SkinTemperature => Some(temperature_measurement_stop()),
            LiveChannel::Ecg(_) => Some(ecg_stop_command()),
            LiveChannel::Activity => None,
        }
    }

    /// A spot measurement ends with its result; the other channels run until stopped or, for the ECG, ended.
    pub(super) fn ends_with_a_reading(self) -> bool {
        !matches!(
            self,
            LiveChannel::HeartRate | LiveChannel::Ecg(_) | LiveChannel::Activity
        )
    }

    /// Any 0x6F reply ends a recording, whatever its status.
    pub(super) fn is_recording_end(self, frame: &Frame) -> bool {
        matches!(self, LiveChannel::Ecg(_)) && is_ecg_status(frame)
    }

    /// The channel's reading in a reply; a zero, or a value outside the reply's stated range, is no reading.
    fn reading(self, frame: &Frame) -> Result<Option<Measurement>, Error> {
        let payload = &frame.payload;
        let measurement = match self {
            LiveChannel::HeartRate if frame.command == DYNAMIC_HEART_RATE_COMMAND => {
                match decode_dynamic_heart_rate(payload)? {
                    DynamicHeartRateReply::HeartRate { bpm } if bpm != 0 => {
                        Some(Measurement::HeartRate { bpm })
                    }
                    _ => None,
                }
            }
            LiveChannel::OxygenSaturation if frame.command == SPO2_COMMAND => {
                let percent = decode_spo2_result(payload)?.percent;
                (percent != 0).then_some(Measurement::OxygenSaturation { percent })
            }
            // The vendor SDK accepts a pressure only as exactly three bytes and ignores any other reply.
            LiveChannel::BloodPressure if frame.command == BLOOD_PRESSURE_COMMAND => {
                decode_blood_pressure_result(payload)
                    .ok()
                    .and_then(|pressure| {
                        blood_pressure_reading(pressure.systolic_mmhg, pressure.diastolic_mmhg)
                    })
            }
            LiveChannel::SkinTemperature if frame.command == TEMPERATURE_COMMAND => {
                match decode_temperature_reply(payload)? {
                    TemperatureReply::Measured {
                        deci_celsius: Some(deci_celsius),
                    } => Some(Measurement::SkinTemperature { deci_celsius }),
                    _ => None,
                }
            }
            LiveChannel::Stress | LiveChannel::HeartRateVariability
                if frame.command == VITALS_COMMAND =>
            {
                self.vital_reading(payload)
            }
            _ => None,
        };
        Ok(measurement)
    }

    /// Other 0xB9 replies are not this channel's, so one that does not decode is no reading.
    fn vital_reading(self, payload: &[u8]) -> Option<Measurement> {
        match (self, decode_vital_reply(payload).ok()?) {
            (
                LiveChannel::Stress,
                VitalReply {
                    vital: Vital::Stress,
                    content: VitalContent::Value(score),
                },
            ) if LIVE_STRESS_SCORES.contains(&score) => Some(Measurement::Stress { score }),
            (
                LiveChannel::HeartRateVariability,
                VitalReply {
                    vital: Vital::Hrv,
                    content: VitalContent::Value(milliseconds),
                },
            ) if HRV_MILLISECONDS.contains(&milliseconds) => {
                Some(Measurement::HeartRateVariability {
                    milliseconds: u16::from(milliseconds),
                })
            }
            _ => None,
        }
    }
}

/// A live measurement: its channel, the clock that dates its readings, and when its ECG recording began.
#[derive(Debug, Clone, Copy)]
pub(super) struct LiveStream {
    pub(super) channel: LiveChannel,
    clock: Clock,
    ecg_start: Option<UnixSeconds>,
}

impl LiveStream {
    pub(super) fn new(channel: LiveChannel, clock: Clock) -> Self {
        LiveStream {
            channel,
            clock,
            ecg_start: None,
        }
    }

    pub(super) fn reading_sample(&self, frame: &Frame) -> Result<Option<Sample>, Error> {
        let now = (self.clock)();
        Ok(self.channel.reading(frame)?.map(|measurement| Sample {
            start: now,
            end: now,
            measurement,
        }))
    }

    /// One notification's samples, every one carrying the start of the recording.
    pub(super) fn ecg_piece(&mut self, value: &[u8]) -> Result<Option<EcgRecording>, Error> {
        let LiveChannel::Ecg(front_end) = self.channel else {
            return Ok(None);
        };
        let raw_samples = front_end.decode_samples(value)?;
        if raw_samples.is_empty() {
            return Ok(None);
        }
        let start = *self.ecg_start.get_or_insert_with(self.clock);
        Ok(Some(ecg_recording(start, raw_samples)))
    }

    /// Today's totals run from local midnight to now; a total of zero is no reading.
    pub(super) fn day_totals(
        &self,
        value: &[u8],
        offset: UtcOffset,
    ) -> Result<Vec<Sample>, SessionError> {
        if self.channel != LiveChannel::Activity {
            return Ok(Vec::new());
        }
        let totals = decode_today_activity(value)?;
        let now = (self.clock)();
        let midnight = LocalDay::containing(now, offset)
            .instant(0)
            .ok_or(InstantOutOfRange)?;
        Ok([totals.step_count(), totals.distance(), totals.energy()]
            .into_iter()
            .flatten()
            .map(|measurement| Sample {
                start: midnight,
                end: now,
                measurement,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: UnixSeconds = UnixSeconds(1_796_000_000);
    const MIDNIGHT: UnixSeconds = UnixSeconds(1_795_977_000);
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };

    fn now() -> UnixSeconds {
        NOW
    }

    fn stream(channel: LiveChannel) -> LiveStream {
        LiveStream::new(channel, now)
    }

    fn reply(command: u8, payload: &[u8]) -> Frame {
        Frame {
            command,
            payload: payload.to_vec(),
        }
    }

    fn measurement(channel: LiveChannel, frame: &Frame) -> Option<Measurement> {
        stream(channel)
            .reading_sample(frame)
            .ok()
            .flatten()
            .map(|sample| sample.measurement)
    }

    #[test]
    fn streams_the_dynamic_heart_rate_for_a_heart_rate() {
        assert_eq!(
            LiveChannel::HeartRate.start_command(),
            Some(dynamic_heart_rate_start())
        );
    }

    #[test]
    fn stops_the_dynamic_heart_rate_with_ff() {
        assert_eq!(
            LiveChannel::HeartRate.stop_command(),
            Some(dynamic_heart_rate_stop())
        );
    }

    #[test]
    fn starts_stress_in_group_01() {
        assert_eq!(
            LiveChannel::Stress.start_command(),
            Some(vital_measurement_start(Vital::Stress))
        );
    }

    #[test]
    fn starts_the_variability_in_group_06() {
        assert_eq!(
            LiveChannel::HeartRateVariability.start_command(),
            Some(vital_measurement_start(Vital::Hrv))
        );
    }

    #[test]
    fn needs_no_command_for_the_day_totals() {
        assert_eq!(LiveChannel::Activity.start_command(), None);
    }

    #[test]
    fn has_no_live_channel_for_an_ecg_without_its_chip() {
        assert_eq!(
            LiveChannel::for_measurement(LiveMeasurement::Ecg, None),
            Err(UnsupportedMeasurement(LiveMeasurement::Ecg))
        );
    }

    #[test]
    fn reads_a_dynamic_heart_rate_from_the_first_byte() {
        assert_eq!(
            measurement(LiveChannel::HeartRate, &reply(0x68, &[72, 0x00])),
            Some(Measurement::HeartRate { bpm: 72 })
        );
    }

    #[test]
    fn skips_a_zero_dynamic_heart_rate() {
        assert_eq!(
            measurement(LiveChannel::HeartRate, &reply(0x68, &[0, 0x00])),
            None
        );
    }

    #[test]
    fn skips_a_workout_update_in_the_dynamic_heart_rate_reply() {
        assert_eq!(
            measurement(LiveChannel::HeartRate, &reply(0x68, &[72, 0x01])),
            None
        );
    }

    #[test]
    fn reads_the_spo2_percent_from_the_first_byte() {
        assert_eq!(
            measurement(LiveChannel::OxygenSaturation, &reply(0x6B, &[97])),
            Some(Measurement::OxygenSaturation { percent: 97 })
        );
    }

    #[test]
    fn skips_a_zero_spo2() {
        assert_eq!(
            measurement(LiveChannel::OxygenSaturation, &reply(0x6B, &[0])),
            None
        );
    }

    #[test]
    fn keeps_a_live_spo2_below_90() {
        assert_eq!(
            measurement(LiveChannel::OxygenSaturation, &reply(0x6B, &[88])),
            Some(Measurement::OxygenSaturation { percent: 88 })
        );
    }

    #[test]
    fn keeps_a_dynamic_heart_rate_above_200() {
        assert_eq!(
            measurement(LiveChannel::HeartRate, &reply(0x68, &[210, 0x00])),
            Some(Measurement::HeartRate { bpm: 210 })
        );
    }

    #[test]
    fn reads_systolic_before_diastolic_after_an_unread_byte() {
        assert_eq!(
            measurement(LiveChannel::BloodPressure, &reply(0x69, &[0, 120, 80])),
            Some(Measurement::BloodPressure {
                systolic_mmhg: 120,
                diastolic_mmhg: 80
            })
        );
    }

    #[test]
    fn ignores_a_blood_pressure_reply_of_another_length() {
        assert_eq!(
            measurement(LiveChannel::BloodPressure, &reply(0x69, &[120, 80])),
            None
        );
    }

    #[test]
    fn reads_the_temperature_result_in_tenths_of_a_degree() {
        assert_eq!(
            measurement(
                LiveChannel::SkinTemperature,
                &reply(0x3B, &[0x00, 0x5F, 0x01])
            ),
            Some(Measurement::SkinTemperature { deci_celsius: 351 })
        );
    }

    #[test]
    fn skips_the_temperature_measuring_state() {
        assert_eq!(
            measurement(LiveChannel::SkinTemperature, &reply(0x3B, &[0x01, 0x01])),
            None
        );
    }

    #[test]
    fn skips_a_temperature_outside_30_to_45_degrees() {
        assert_eq!(
            measurement(
                LiveChannel::SkinTemperature,
                &reply(0x3B, &[0x00, 0x00, 0x00])
            ),
            None
        );
    }

    #[test]
    fn reads_the_stress_score_from_the_third_byte_of_a_group_11_reply() {
        assert_eq!(
            measurement(LiveChannel::Stress, &reply(0xB9, &[0x11, 0x00, 42])),
            Some(Measurement::Stress { score: 42 })
        );
    }

    #[test]
    fn skips_a_live_stress_of_100() {
        assert_eq!(
            measurement(LiveChannel::Stress, &reply(0xB9, &[0x11, 0x00, 100])),
            None
        );
    }

    #[test]
    fn gives_a_stress_channel_no_variability_reply() {
        assert_eq!(
            measurement(LiveChannel::Stress, &reply(0xB9, &[0x16, 0x00, 42])),
            None
        );
    }

    #[test]
    fn reads_the_variability_in_milliseconds_from_a_group_16_reply() {
        assert_eq!(
            measurement(
                LiveChannel::HeartRateVariability,
                &reply(0xB9, &[0x16, 0x00, 48])
            ),
            Some(Measurement::HeartRateVariability { milliseconds: 48 })
        );
    }

    #[test]
    fn dates_a_reading_by_the_clock() {
        let sample = stream(LiveChannel::OxygenSaturation)
            .reading_sample(&reply(0x6B, &[97]))
            .ok()
            .flatten();

        assert_eq!(
            sample.map(|sample| (sample.start, sample.end)),
            Some((NOW, NOW))
        );
    }

    #[test]
    fn ends_a_spot_measurement_with_its_reading() {
        assert!(LiveChannel::OxygenSaturation.ends_with_a_reading());
    }

    #[test]
    fn keeps_the_dynamic_heart_rate_going_after_a_reading() {
        assert!(!LiveChannel::HeartRate.ends_with_a_reading());
    }

    #[test]
    fn takes_any_0x6f_reply_as_the_end_of_an_ecg() {
        assert!(LiveChannel::Ecg(EcgFrontEnd::Ti).is_recording_end(&reply(0x6F, &[3])));
    }

    #[test]
    fn gives_a_ti_ecg_piece_its_signed_samples_at_125_hz() {
        let recording = stream(LiveChannel::Ecg(EcgFrontEnd::Ti))
            .ecg_piece(&[0x01, 0x00, 0xFF, 0xFF])
            .ok()
            .flatten();

        assert_eq!(
            recording,
            Some(EcgRecording {
                start: NOW,
                sample_rate_hz: 125,
                raw_samples: vec![1, -1],
                microvolts_per_unit: None,
            })
        );
    }

    #[test]
    fn starts_every_ecg_piece_at_the_first_piece() {
        fn later() -> UnixSeconds {
            UnixSeconds(1_796_000_010)
        }
        let mut live = LiveStream::new(LiveChannel::Ecg(EcgFrontEnd::Ti), now);
        live.ecg_piece(&[0x01, 0x00]).expect("a whole sample");
        live.clock = later;

        assert_eq!(
            live.ecg_piece(&[0x02, 0x00])
                .ok()
                .flatten()
                .map(|recording| recording.start),
            Some(NOW)
        );
    }

    #[test]
    fn rejects_an_ecg_piece_cut_inside_a_sample() {
        assert_eq!(
            stream(LiveChannel::Ecg(EcgFrontEnd::Ti)).ecg_piece(&[0x01]),
            Err(Error::InvalidRecordLength {
                length: 1,
                record_length: 2
            })
        );
    }

    const TOTALS_1234_STEPS_900_M_50_KCAL: [u8; 9] = [0xD2, 0x04, 0, 0x84, 0x03, 0, 0x32, 0, 0];

    #[test]
    fn spans_the_day_totals_from_local_midnight_to_now() {
        let samples = stream(LiveChannel::Activity)
            .day_totals(&TOTALS_1234_STEPS_900_M_50_KCAL, INDIA)
            .ok();

        assert_eq!(
            samples.map(|samples| (samples[0].start, samples[0].end)),
            Some((MIDNIGHT, NOW))
        );
    }

    #[test]
    fn reads_steps_metres_and_kilocalories_of_today() {
        let samples = stream(LiveChannel::Activity)
            .day_totals(&TOTALS_1234_STEPS_900_M_50_KCAL, INDIA)
            .unwrap_or_default();

        assert_eq!(
            samples
                .into_iter()
                .map(|sample| sample.measurement)
                .collect::<Vec<_>>(),
            vec![
                Measurement::StepCount(1_234),
                Measurement::Distance { meters: 900 },
                Measurement::ActiveEnergy { joules: 209_200 },
            ]
        );
    }

    #[test]
    fn skips_a_zero_total() {
        let samples = stream(LiveChannel::Activity)
            .day_totals(&[0xD2, 0x04, 0, 0, 0, 0, 0, 0, 0], INDIA)
            .unwrap_or_default();

        assert_eq!(samples.len(), 1);
    }

    #[test]
    fn gives_a_heart_rate_channel_no_day_totals() {
        let samples = stream(LiveChannel::HeartRate)
            .day_totals(&TOTALS_1234_STEPS_900_M_50_KCAL, INDIA)
            .ok();

        assert_eq!(samples, Some(Vec::new()));
    }
}
