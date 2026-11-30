use super::Error;
use super::commands::{
    BasicParameters, BindAnswer, DeviceAnswer, SettingResult, decode_basic_parameters,
    decode_bind_answer, decode_device_answer, decode_setting_result, decode_sync_status,
};
use super::daily::{
    DailySteps, HeartRateDay, SleepNight, decode_daily_steps, decode_heart_rate_day,
    decode_sleep_night,
};
use super::frame::{
    BLOOD_PRESSURE_KEY, Frame, HEART_RATE_KEY, REPORT_COMMAND, SLEEP_KEY, STEPS_KEY,
};
use super::stored::{
    BloodPressureReading, Spo2Reading, StressReading, TemperatureReading, decode_blood_pressure,
    decode_spo2, decode_stress, decode_temperature,
};

const SYNC_COMPLETE_KEY: u8 = 0x04;
const SYNC_STATUS_KEY: u8 = 0x0F;
const BASIC_PARAMETERS_KEY: u8 = 0x31;
const UNBIND_KEY: u8 = 0x33;
const BIND_ANSWER_KEY: u8 = 0x34;
const SPO2_KEY: u8 = 0x27;
const TEMPERATURE_KEY: u8 = 0x28;
const STRESS_KEY: u8 = 0x38;
const SETTING_RESULT_KEY: u8 = 0x42;
const ONE_KEY_MEASUREMENT_KEY: u8 = 0x0B;
const DEVICE_ANSWER_KEY: u8 = 0xAC;

/// What the watch sends, in answer to the phone or on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    DeviceAnswer(DeviceAnswer),
    /// The result of an on-demand measurement; the watch gives a zero until it has one.
    OneKeyHeartRate {
        bpm: u8,
    },
    BasicParameters(BasicParameters),
    Bind(BindAnswer),
    WatchUnbound,
    SettingResult(SettingResult),
    SyncStatus {
        succeeded: bool,
    },
    SyncComplete,
    Steps(DailySteps),
    Sleep(SleepNight),
    HeartRate(HeartRateDay),
    BloodPressure(Vec<BloodPressureReading>),
    Spo2(Vec<Spo2Reading>),
    Temperature(Vec<TemperatureReading>),
    Stress(Vec<StressReading>),
}

pub fn decode_report(frame: &Frame) -> Result<Report, Error> {
    if frame.command != REPORT_COMMAND {
        return Err(unsupported(frame));
    }
    let value = frame.value.as_slice();
    match frame.key {
        DEVICE_ANSWER_KEY => decode_device_answer(value).map(Report::DeviceAnswer),
        ONE_KEY_MEASUREMENT_KEY => value_head(value).map(|[bpm]| Report::OneKeyHeartRate { bpm }),
        BASIC_PARAMETERS_KEY => decode_basic_parameters(value).map(Report::BasicParameters),
        BIND_ANSWER_KEY => decode_bind_answer(value).map(Report::Bind),
        UNBIND_KEY => Ok(Report::WatchUnbound),
        SETTING_RESULT_KEY => decode_setting_result(value).map(Report::SettingResult),
        SYNC_STATUS_KEY => {
            decode_sync_status(value).map(|succeeded| Report::SyncStatus { succeeded })
        }
        SYNC_COMPLETE_KEY => Ok(Report::SyncComplete),
        STEPS_KEY => decode_daily_steps(value).map(Report::Steps),
        SLEEP_KEY => decode_sleep_night(value).map(Report::Sleep),
        HEART_RATE_KEY => decode_heart_rate_day(value).map(Report::HeartRate),
        BLOOD_PRESSURE_KEY => decode_blood_pressure(value).map(Report::BloodPressure),
        SPO2_KEY => decode_spo2(value).map(Report::Spo2),
        TEMPERATURE_KEY => decode_temperature(value).map(Report::Temperature),
        STRESS_KEY => decode_stress(value).map(Report::Stress),
        _ => Err(unsupported(frame)),
    }
}

fn unsupported(frame: &Frame) -> Error {
    Error::UnsupportedReport {
        command: frame.command,
        key: frame.key,
    }
}

/// `length` bytes from `start`, which the value must hold.
pub(super) fn value_range(value: &[u8], start: usize, length: usize) -> Result<&[u8], Error> {
    value
        .get(start..start + length)
        .ok_or(Error::ValueTooShort {
            length: value.len(),
            minimum: start + length,
        })
}

/// The first `LENGTH` bytes of a value, which must have at least that many.
pub(super) fn value_head<const LENGTH: usize>(value: &[u8]) -> Result<[u8; LENGTH], Error> {
    value
        .first_chunk::<LENGTH>()
        .copied()
        .ok_or(Error::ValueTooShort {
            length: value.len(),
            minimum: LENGTH,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(key: u8, value: &[u8]) -> Frame {
        Frame {
            command: REPORT_COMMAND,
            key,
            value: value.to_vec(),
        }
    }

    #[test]
    fn routes_a_bind_answer_by_its_key() {
        assert_eq!(
            decode_report(&report(0x34, &[0x00, 0x01])),
            Ok(Report::Bind(BindAnswer::Accepted))
        );
    }

    #[test]
    fn routes_a_one_key_measurement_by_its_key() {
        assert_eq!(
            decode_report(&report(0x0B, &[72])),
            Ok(Report::OneKeyHeartRate { bpm: 72 })
        );
    }

    #[test]
    fn rejects_a_one_key_measurement_without_a_value() {
        assert_eq!(
            decode_report(&report(0x0B, &[])),
            Err(Error::ValueTooShort {
                length: 0,
                minimum: 1
            })
        );
    }

    #[test]
    fn routes_a_device_answer_by_its_key() {
        let decoded = decode_report(&report(0xAC, &[0x01, 0x00]));

        assert!(matches!(decoded, Ok(Report::DeviceAnswer(_))));
    }

    #[test]
    fn routes_basic_parameters_by_their_key() {
        let decoded = decode_report(&report(0x31, &[0x00, 0x17, 0x00, 0x00]));

        assert!(matches!(decoded, Ok(Report::BasicParameters(_))));
    }

    #[test]
    fn routes_a_setting_result_by_its_key() {
        let decoded = decode_report(&report(0x42, &[0x01, 0x00, 0x01]));

        assert!(matches!(decoded, Ok(Report::SettingResult(_))));
    }

    #[test]
    fn routes_a_sync_status_by_its_key() {
        assert_eq!(
            decode_report(&report(0x0F, &[0x01])),
            Ok(Report::SyncStatus { succeeded: true })
        );
    }

    #[test]
    fn routes_daily_steps_by_their_key() {
        let decoded = decode_report(&report(0x02, &[0x35, 0x7C, 0x00, 0x00]));

        assert!(matches!(decoded, Ok(Report::Steps(_))));
    }

    #[test]
    fn routes_a_sleep_night_by_its_key() {
        let decoded = decode_report(&report(0x03, &[0x35, 0x7C, 0x00]));

        assert!(matches!(decoded, Ok(Report::Sleep(_))));
    }

    #[test]
    fn routes_a_heart_rate_day_by_its_key() {
        let mut value = vec![0x35, 0x7C, 0x00, 0x00];
        value.extend([0; 288]);

        assert!(matches!(
            decode_report(&report(0x0D, &value)),
            Ok(Report::HeartRate(_))
        ));
    }

    #[test]
    fn routes_stored_blood_pressure_by_its_key() {
        let decoded = decode_report(&report(0x10, &[0x00, 0x00, 0x00]));

        assert!(matches!(decoded, Ok(Report::BloodPressure(_))));
    }

    #[test]
    fn routes_stored_spo2_by_its_key() {
        let decoded = decode_report(&report(0x27, &[0x00, 0x00, 0x00]));

        assert!(matches!(decoded, Ok(Report::Spo2(_))));
    }

    #[test]
    fn routes_stored_temperature_by_its_key() {
        let decoded = decode_report(&report(0x28, &[0x00, 0x00, 0x00]));

        assert!(matches!(decoded, Ok(Report::Temperature(_))));
    }

    #[test]
    fn routes_stored_stress_by_its_key() {
        let decoded = decode_report(&report(0x38, &[0x00, 0x00, 0x00]));

        assert!(matches!(decoded, Ok(Report::Stress(_))));
    }

    #[test]
    fn reads_an_unbind_from_the_watch_menu() {
        assert_eq!(decode_report(&report(0x33, &[])), Ok(Report::WatchUnbound));
    }

    #[test]
    fn reads_the_end_of_the_daily_upload() {
        assert_eq!(decode_report(&report(0x04, &[])), Ok(Report::SyncComplete));
    }

    #[test]
    fn rejects_a_value_shorter_than_its_fields() {
        assert_eq!(
            decode_report(&report(0x34, &[0x00])),
            Err(Error::ValueTooShort {
                length: 1,
                minimum: 2
            })
        );
    }

    #[test]
    fn rejects_a_key_it_does_not_decode() {
        assert_eq!(
            decode_report(&report(0x7F, &[72])),
            Err(Error::UnsupportedReport {
                command: 0x03,
                key: 0x7F
            })
        );
    }

    #[test]
    fn rejects_a_frame_that_is_not_a_watch_report() {
        let request = Frame {
            command: 0x01,
            key: 0x34,
            value: vec![0x00, 0x01],
        };

        assert_eq!(
            decode_report(&request),
            Err(Error::UnsupportedReport {
                command: 0x01,
                key: 0x34
            })
        );
    }
}
