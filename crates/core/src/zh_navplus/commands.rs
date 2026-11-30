use super::Error;
use super::clock::pack_time;
use super::frame::{ChecksumMode, request_frame};
use super::report::value_head;
use crate::time::{LocalDateTime, UtcOffset};

const SET_TIME_KEY: u8 = 0x01;
const GET_BASIC_PARAMETERS_KEY: u8 = 0x59;
/// The key of the measure commands, which the watch repeats in its answer to them.
pub(super) const MEASURE_KEY: u8 = 0x19;
const SET_TIME_ZONE_KEY: u8 = 0x69;
const BIND_KEY: u8 = 0x6C;
const BIND_REQUEST: u8 = 0x00;
const BIND_INQUIRY: u8 = 0x01;
const YES: u8 = 1;
const NO: u8 = 0;
const SUCCESS: u8 = 1;
const MINUTES_PER_QUARTER_HOUR: i16 = 15;
const ATT_OVERHEAD: u16 = 3;
const MINIMUM_PACKET_SIZE: u16 = 20;
const EVERY_PACKET_ANSWERED_BIT: u8 = 0b1000_0000;

/// First pairing: the wearer accepts or refuses on the watch.
pub fn bind_request_command() -> Vec<u8> {
    request_frame(BIND_KEY, &[BIND_REQUEST])
}

/// On reconnect: asks whether the watch is still bound.
pub fn bind_inquiry_command() -> Vec<u8> {
    request_frame(BIND_KEY, &[BIND_INQUIRY])
}

/// Asks for the MTU, the checksum mode and whether every packet needs an answer.
pub fn basic_parameters_command() -> Vec<u8> {
    request_frame(GET_BASIC_PARAMETERS_KEY, &[])
}

/// The vendor app sends only this before the watch pushes its daily reports.
pub fn set_time_command(time: LocalDateTime) -> Result<Vec<u8>, Error> {
    Ok(request_frame(SET_TIME_KEY, &pack_time(time)?.to_be_bytes()))
}

/// The offset in quarter hours, truncated toward zero as the vendor app does.
pub fn set_time_zone_command(offset: UtcOffset) -> Result<Vec<u8>, Error> {
    let quarter_hours = i8::try_from(offset.minutes / MINUTES_PER_QUARTER_HOUR).map_err(|_| {
        Error::UtcOffsetOutOfRange {
            minutes: offset.minutes,
        }
    })?;
    Ok(request_frame(
        SET_TIME_ZONE_KEY,
        &quarter_hours.to_be_bytes(),
    ))
}

/// Starts an on-demand heart-rate measurement; the result arrives as a one-key measurement report.
pub(super) fn measure_start_command() -> Vec<u8> {
    request_frame(MEASURE_KEY, &[YES])
}

pub(super) fn measure_stop_command() -> Vec<u8> {
    request_frame(MEASURE_KEY, &[NO])
}

/// The watch acknowledges a phone command; the vendor app documents no `status` meanings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceAnswer {
    pub answered_key: u8,
    pub status: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BasicParameters {
    pub mtu: u16,
    pub checksum: ChecksumMode,
    pub every_packet_answered: bool,
}

impl BasicParameters {
    /// Bytes per write: the MTU less the ATT header, never below 20.
    pub fn packet_size(&self) -> usize {
        usize::from(
            self.mtu
                .saturating_sub(ATT_OVERHEAD)
                .max(MINIMUM_PACKET_SIZE),
        )
    }
}

/// `Accepted` or `Refused` answer a bind request; `Bound` or `NotBound` a bind inquiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindAnswer {
    Accepted,
    Refused,
    Bound,
    NotBound,
}

/// `setting_key` names the setting, 1 being the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingResult {
    pub setting_key: u8,
    pub succeeded: bool,
}

pub(super) fn decode_device_answer(value: &[u8]) -> Result<DeviceAnswer, Error> {
    let [answered_key, status] = value_head(value)?;
    Ok(DeviceAnswer {
        answered_key,
        status,
    })
}

pub(super) fn decode_basic_parameters(value: &[u8]) -> Result<BasicParameters, Error> {
    let [mtu_high, mtu_low, checksum, flags] = value_head(value)?;
    Ok(BasicParameters {
        mtu: u16::from_be_bytes([mtu_high, mtu_low]),
        checksum: ChecksumMode::try_from(checksum)?,
        every_packet_answered: flags & EVERY_PACKET_ANSWERED_BIT != 0,
    })
}

pub(super) fn decode_bind_answer(value: &[u8]) -> Result<BindAnswer, Error> {
    match value_head(value)? {
        [BIND_REQUEST, YES] => Ok(BindAnswer::Accepted),
        [BIND_REQUEST, NO] => Ok(BindAnswer::Refused),
        [BIND_INQUIRY, YES] => Ok(BindAnswer::Bound),
        [BIND_INQUIRY, NO] => Ok(BindAnswer::NotBound),
        [kind, result] => Err(Error::UnknownBindAnswer { kind, result }),
    }
}

/// The byte between the key and the result is not documented.
pub(super) fn decode_setting_result(value: &[u8]) -> Result<SettingResult, Error> {
    let [setting_key, _, result] = value_head(value)?;
    Ok(SettingResult {
        setting_key,
        succeeded: result == SUCCESS,
    })
}

pub(super) fn decode_sync_status(value: &[u8]) -> Result<bool, Error> {
    let [status] = value_head(value)?;
    Ok(status == SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_documented_bind_request() {
        assert_eq!(
            bind_request_command(),
            vec![
                0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x6C, 0x00, 0x01, 0x00
            ]
        );
    }

    #[test]
    fn builds_the_documented_bind_inquiry() {
        assert_eq!(
            bind_inquiry_command(),
            vec![
                0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x6C, 0x00, 0x01, 0x01
            ]
        );
    }

    #[test]
    fn builds_the_documented_basic_parameters_request() {
        assert_eq!(
            basic_parameters_command(),
            vec![
                0xAB, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x59, 0x00, 0x00
            ]
        );
    }

    #[test]
    fn builds_a_set_time_frame_with_the_packed_time() {
        let time = LocalDateTime {
            year: 2026,
            month: 11,
            day: 29,
            hour: 10,
            minute: 30,
            second: 15,
        };

        assert_eq!(
            set_time_command(time),
            Ok(vec![
                0xAB, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x04, 0x6A,
                0xFA, 0xA7, 0x8F
            ])
        );
    }

    #[test]
    fn sends_the_india_offset_as_22_quarter_hours() {
        assert_eq!(
            set_time_zone_command(UtcOffset { minutes: 330 }),
            Ok(vec![
                0xAB, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x69, 0x00, 0x01, 0x16
            ])
        );
    }

    #[test]
    fn sends_a_negative_offset_as_a_signed_byte() {
        let command = set_time_zone_command(UtcOffset { minutes: -210 });

        assert_eq!(command.map(|frame| frame[13]), Ok(0xF2));
    }

    #[test]
    fn rejects_an_offset_beyond_a_signed_byte_of_quarter_hours() {
        assert_eq!(
            set_time_zone_command(UtcOffset { minutes: 2_000 }),
            Err(Error::UtcOffsetOutOfRange { minutes: 2_000 })
        );
    }

    #[test]
    fn decodes_basic_parameters() {
        assert_eq!(
            decode_basic_parameters(&[0x00, 0xF7, 0x01, 0x80]),
            Ok(BasicParameters {
                mtu: 247,
                checksum: ChecksumMode::Crc32,
                every_packet_answered: true,
            })
        );
    }

    #[test]
    fn rejects_an_undocumented_checksum_mode() {
        assert_eq!(
            decode_basic_parameters(&[0x00, 0xF7, 0x02, 0x00]),
            Err(Error::UnknownChecksumMode { mode: 2 })
        );
    }

    #[test]
    fn writes_the_mtu_less_the_att_header() {
        let parameters = BasicParameters {
            mtu: 247,
            checksum: ChecksumMode::Crc8,
            every_packet_answered: false,
        };

        assert_eq!(parameters.packet_size(), 244);
    }

    #[test]
    fn never_writes_less_than_20_bytes() {
        let parameters = BasicParameters {
            mtu: 20,
            checksum: ChecksumMode::Crc8,
            every_packet_answered: false,
        };

        assert_eq!(parameters.packet_size(), 20);
    }

    #[test]
    fn maps_every_documented_bind_answer() {
        let answers: Vec<_> = [[0, 1], [0, 0], [1, 1], [1, 0]]
            .iter()
            .map(|value| decode_bind_answer(value))
            .collect();

        assert_eq!(
            answers,
            vec![
                Ok(BindAnswer::Accepted),
                Ok(BindAnswer::Refused),
                Ok(BindAnswer::Bound),
                Ok(BindAnswer::NotBound)
            ]
        );
    }

    #[test]
    fn rejects_an_undocumented_bind_answer() {
        assert_eq!(
            decode_bind_answer(&[0x02, 0x01]),
            Err(Error::UnknownBindAnswer { kind: 2, result: 1 })
        );
    }

    #[test]
    fn decodes_a_device_answer() {
        assert_eq!(
            decode_device_answer(&[0x01, 0x00]),
            Ok(DeviceAnswer {
                answered_key: 0x01,
                status: 0x00
            })
        );
    }

    #[test]
    fn decodes_a_successful_setting_result() {
        assert_eq!(
            decode_setting_result(&[0x01, 0x00, 0x01]),
            Ok(SettingResult {
                setting_key: 1,
                succeeded: true
            })
        );
    }

    #[test]
    fn reads_a_sync_status_other_than_1_as_failed() {
        assert_eq!(decode_sync_status(&[0x00]), Ok(false));
    }
}
