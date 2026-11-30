use super::bytes::{array_at, byte_at, date_time_at, u16_at};
use super::{Error, ShortFrame, encode_short_frame};
use crate::time::{LocalDate, LocalDateTime, UtcOffset};

const GET_COMMAND: u8 = 0x02;
const SET_COMMAND: u8 = 0x03;
const BIND_COMMAND: u8 = 0x04;
const BASIC_INFO_KEY: u8 = 0x01;
const FUNCTION_TABLE_KEY: u8 = 0x02;
const BATTERY_INFO_KEY: u8 = 0x05;
const EXTENDED_FUNCTION_TABLE_KEY: u8 = 0x07;
const TIME_KEY: u8 = 0x01;
const BIND_KEY: u8 = 0x01;
const BIND_REFUSED_KEY: u8 = 0x04;
const ENCRYPTED_AUTH_KEY: u8 = 0x05;
const ENCRYPTED_CODE_KEY: u8 = 0x06;

const BIND_MARKER: [u8; 2] = [0xF1, 0x01];
const BIND_VERSION: u8 = 1;
const VENDOR_OS_TYPE: u8 = 2;
const VENDOR_OS_VERSION: u8 = 2;
const CLEAN_DATA: u8 = 1;

const BIND_RESULT_OFFSET: usize = 0;
const BIND_AUTH_LENGTH_OFFSET: usize = 1;
const BIND_CHALLENGE_OFFSET: usize = 2;
const ENCRYPTED_CODE_CHALLENGE_OFFSET: usize = 1;
const BIND_ACCEPTED: u8 = 0;
const BIND_FAILED: u8 = 1;
const ALREADY_BOUND: u8 = 2;
const NO_AUTH: u8 = 0;
const CHALLENGE_LENGTH: usize = 12;
const CHALLENGE_AUTH_LENGTH: u8 = CHALLENGE_LENGTH as u8;
const CHALLENGE_HALF: usize = CHALLENGE_LENGTH / 2;
const AUTH_ACCEPTED: u8 = 0;

const RESERVED_TIME_BYTES: [u8; 4] = [0; 4];
const MINUTES_PER_HOUR: i32 = 60;
const HUNDREDTHS_PER_HOUR: i32 = 100;
const WEST_BIAS_HOURS: i32 = 12;

const EXTENDED_TABLE_FLAG_OFFSET: usize = 3;
const EXTENDED_TABLE_FLAG: u8 = 0x40;
const HUNDREDTHS_ZONE_FLAG_OFFSET: usize = 1;
const HUNDREDTHS_ZONE_FLAG: u8 = 0x04;

const DEVICE_ID_OFFSET: usize = 0;
const FIRMWARE_VERSION_OFFSET: usize = 2;
const BATTERY_STATUS_OFFSET: usize = 4;
const BATTERY_PERCENT_OFFSET: usize = 5;
const PAIR_FLAG_OFFSET: usize = 6;
const PAIRED: u8 = 1;

const VOLTAGE_OFFSET: usize = 1;
const LEVEL_OFFSET: usize = 4;
const LAST_CHARGE_OFFSET: usize = 5;

/// The 12-byte code the watch sends at bind and on request; its answer proves the phone was bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChallengeCode {
    pub version: u8,
    pub bytes: [u8; CHALLENGE_LENGTH],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindReply {
    Bound,
    /// Answer with `encrypted_auth_request` and keep the code for later connects.
    Challenge(ChallengeCode),
    /// The watch shows a code of this many digits for the user to type in.
    CodeRequired {
        digits: u8,
    },
    Failed,
    AlreadyBound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStatus {
    Normal,
    Charging,
    Full,
    Low,
    Other(u8),
}

impl From<u8> for BatteryStatus {
    fn from(code: u8) -> Self {
        match code {
            0 => BatteryStatus::Normal,
            1 => BatteryStatus::Charging,
            2 => BatteryStatus::Full,
            3 => BatteryStatus::Low,
            other => BatteryStatus::Other(other),
        }
    }
}

/// `device_id` is the IDO model id the vendor app picks watch faces and firmware by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BasicInfo {
    pub device_id: u16,
    pub firmware_version: u8,
    pub battery_status: BatteryStatus,
    pub battery_percent: u8,
    pub paired: bool,
}

/// The vendor does not state the voltage unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryInfo {
    pub level_percent: u8,
    pub raw_voltage: u16,
    pub last_charged_at: LocalDateTime,
}

/// How the watch takes the zone of a set time; IDO's SDK docs call hundredths `setTimeZoneFloat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeZoneFormat {
    WholeHours,
    Hundredths,
}

impl TimeZoneFormat {
    fn units_per_hour(self) -> i32 {
        match self {
            TimeZoneFormat::WholeHours => 1,
            TimeZoneFormat::Hundredths => HUNDREDTHS_PER_HOUR,
        }
    }

    /// Truncated toward zero; east as is, west as 12 hours plus its magnitude, per IDO's SDK docs.
    fn encode_offset(self, offset: UtcOffset) -> u16 {
        let units_per_hour = self.units_per_hour();
        let zone = i32::from(offset.minutes) * units_per_hour / MINUTES_PER_HOUR;
        let west_bias = if zone < 0 {
            WEST_BIAS_HOURS * units_per_hour
        } else {
            0
        };
        u16::try_from(west_bias + zone.abs()).expect("any i16 offset encodes within a u16")
    }
}

/// Starts binding with the values the vendor SDK sends, which also ask the watch to clear its data.
pub fn bind_request() -> Vec<u8> {
    let payload = [
        BIND_MARKER[0],
        BIND_MARKER[1],
        BIND_VERSION,
        VENDOR_OS_TYPE,
        VENDOR_OS_VERSION,
        CLEAN_DATA,
    ];
    encode_short_frame(BIND_COMMAND, BIND_KEY, &payload).expect("a bind request fits a frame")
}

pub fn decode_bind_reply(payload: &[u8]) -> Result<BindReply, Error> {
    match byte_at(payload, BIND_RESULT_OFFSET)? {
        BIND_ACCEPTED => accepted_bind(payload),
        BIND_FAILED => Ok(BindReply::Failed),
        ALREADY_BOUND => Ok(BindReply::AlreadyBound),
        code => Err(Error::UnknownBindResult { code }),
    }
}

fn accepted_bind(payload: &[u8]) -> Result<BindReply, Error> {
    match byte_at(payload, BIND_AUTH_LENGTH_OFFSET)? {
        NO_AUTH => Ok(BindReply::Bound),
        CHALLENGE_AUTH_LENGTH => {
            challenge_code(payload, BIND_CHALLENGE_OFFSET).map(BindReply::Challenge)
        }
        digits => Ok(BindReply::CodeRequired { digits }),
    }
}

/// The user refused the bind on the watch.
pub fn is_bind_refusal(frame: &ShortFrame) -> bool {
    frame.command == BIND_COMMAND && frame.key == BIND_REFUSED_KEY
}

/// Asks the watch for its challenge again, for a connect with no stored code.
pub fn encrypted_code_request() -> Vec<u8> {
    encode_short_frame(BIND_COMMAND, ENCRYPTED_CODE_KEY, &[])
        .expect("an empty payload fits a frame")
}

pub fn decode_encrypted_code(payload: &[u8]) -> Result<ChallengeCode, Error> {
    challenge_code(payload, ENCRYPTED_CODE_CHALLENGE_OFFSET)
}

fn challenge_code(payload: &[u8], version_offset: usize) -> Result<ChallengeCode, Error> {
    Ok(ChallengeCode {
        version: byte_at(payload, version_offset)?,
        bytes: array_at(payload, version_offset + 1)?,
    })
}

/// Answers code c0..c11 with c6..c11 followed by c0^c6 .. c5^c11, at bind and on every connect while bound.
pub fn encrypted_auth_request(code: &ChallengeCode) -> Vec<u8> {
    let (first_half, second_half) = code.bytes.split_at(CHALLENGE_HALF);
    let mixed: Vec<u8> = first_half
        .iter()
        .zip(second_half)
        .map(|(first, second)| first ^ second)
        .collect();
    let payload = [&[CHALLENGE_AUTH_LENGTH, code.version], second_half, &mixed].concat();
    encode_short_frame(BIND_COMMAND, ENCRYPTED_AUTH_KEY, &payload)
        .expect("a challenge answer fits a frame")
}

pub fn decode_encrypted_auth_reply(payload: &[u8]) -> Result<(), Error> {
    match byte_at(payload, 0)? {
        AUTH_ACCEPTED => Ok(()),
        code => Err(Error::AuthRejected { code }),
    }
}

/// Local time, weekday and the zone in the format the watch reports.
pub fn set_time_request(
    time: LocalDateTime,
    offset: UtcOffset,
    zone_format: TimeZoneFormat,
) -> Vec<u8> {
    let date = LocalDate {
        year: time.year,
        month: time.month,
        day: time.day,
    };
    let zone = zone_format.encode_offset(offset);
    let payload = [
        &time.year.to_le_bytes()[..],
        &[
            time.month,
            time.day,
            time.hour,
            time.minute,
            time.second,
            date.weekday().days_from_monday(),
        ],
        &RESERVED_TIME_BYTES,
        &zone.to_le_bytes(),
    ]
    .concat();
    encode_short_frame(SET_COMMAND, TIME_KEY, &payload).expect("a set time request fits a frame")
}

pub fn function_table_request() -> Vec<u8> {
    encode_short_frame(GET_COMMAND, FUNCTION_TABLE_KEY, &[]).expect("an empty payload fits a frame")
}

/// Read only when the function table lists it.
pub fn extended_function_table_request() -> Vec<u8> {
    encode_short_frame(GET_COMMAND, EXTENDED_FUNCTION_TABLE_KEY, &[])
        .expect("an empty payload fits a frame")
}

pub fn has_extended_function_table(function_table: &[u8]) -> bool {
    has_flag(
        function_table,
        EXTENDED_TABLE_FLAG_OFFSET,
        EXTENDED_TABLE_FLAG,
    )
}

pub fn decode_time_zone_format(extended_function_table: &[u8]) -> TimeZoneFormat {
    if has_flag(
        extended_function_table,
        HUNDREDTHS_ZONE_FLAG_OFFSET,
        HUNDREDTHS_ZONE_FLAG,
    ) {
        TimeZoneFormat::Hundredths
    } else {
        TimeZoneFormat::WholeHours
    }
}

/// A table too short to hold the flag lacks it.
fn has_flag(table: &[u8], offset: usize, flag: u8) -> bool {
    byte_at(table, offset).is_ok_and(|byte| byte & flag != 0)
}

pub fn basic_info_request() -> Vec<u8> {
    encode_short_frame(GET_COMMAND, BASIC_INFO_KEY, &[]).expect("an empty payload fits a frame")
}

pub fn decode_basic_info(payload: &[u8]) -> Result<BasicInfo, Error> {
    Ok(BasicInfo {
        device_id: u16_at(payload, DEVICE_ID_OFFSET)?,
        firmware_version: byte_at(payload, FIRMWARE_VERSION_OFFSET)?,
        battery_status: BatteryStatus::from(byte_at(payload, BATTERY_STATUS_OFFSET)?),
        battery_percent: byte_at(payload, BATTERY_PERCENT_OFFSET)?,
        paired: byte_at(payload, PAIR_FLAG_OFFSET)? == PAIRED,
    })
}

pub fn battery_info_request() -> Vec<u8> {
    encode_short_frame(GET_COMMAND, BATTERY_INFO_KEY, &[]).expect("an empty payload fits a frame")
}

pub fn decode_battery_info(payload: &[u8]) -> Result<BatteryInfo, Error> {
    Ok(BatteryInfo {
        level_percent: byte_at(payload, LEVEL_OFFSET)?,
        raw_voltage: u16_at(payload, VOLTAGE_OFFSET)?,
        last_charged_at: date_time_at(payload, LAST_CHARGE_OFFSET)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ido::decode_short_frame;

    const CODE: ChallengeCode = ChallengeCode {
        version: 1,
        bytes: [
            0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB,
        ],
    };
    const EVENING: LocalDateTime = LocalDateTime {
        year: 2026,
        month: 11,
        day: 29,
        hour: 19,
        minute: 30,
        second: 15,
    };
    const INDIA: UtcOffset = UtcOffset { minutes: 330 };
    const NEWFOUNDLAND: UtcOffset = UtcOffset { minutes: -210 };
    const ZONE_FIELD: usize = 14;

    #[test]
    fn builds_the_documented_bind_request() {
        assert_eq!(
            bind_request(),
            vec![0x04, 0x01, 0xF1, 0x01, 0x01, 0x02, 0x02, 0x01]
        );
    }

    #[test]
    fn builds_the_documented_two_byte_requests() {
        assert_eq!(
            [
                encrypted_code_request(),
                basic_info_request(),
                battery_info_request(),
                function_table_request(),
                extended_function_table_request()
            ],
            [
                vec![0x04, 0x06],
                vec![0x02, 0x01],
                vec![0x02, 0x05],
                vec![0x02, 0x02],
                vec![0x02, 0x07]
            ]
        );
    }

    #[test]
    fn reads_a_bind_without_authentication() {
        assert_eq!(decode_bind_reply(&[0x00, 0x00]), Ok(BindReply::Bound));
    }

    #[test]
    fn reads_the_challenge_of_an_encrypted_bind() {
        let payload = [&[0x00, 0x0C, 0x01][..], &CODE.bytes].concat();

        assert_eq!(decode_bind_reply(&payload), Ok(BindReply::Challenge(CODE)));
    }

    #[test]
    fn rejects_a_challenge_cut_short() {
        let payload = [&[0x00, 0x0C, 0x01][..], &CODE.bytes[..6]].concat();

        assert_eq!(
            decode_bind_reply(&payload),
            Err(Error::PayloadTooShort {
                length: 9,
                needed: 15
            })
        );
    }

    #[test]
    fn reads_a_bind_that_needs_a_typed_code() {
        assert_eq!(
            decode_bind_reply(&[0x00, 0x04]),
            Ok(BindReply::CodeRequired { digits: 4 })
        );
    }

    #[test]
    fn reads_a_failed_and_an_already_bound_reply() {
        assert_eq!(
            (decode_bind_reply(&[0x01]), decode_bind_reply(&[0x02])),
            (Ok(BindReply::Failed), Ok(BindReply::AlreadyBound))
        );
    }

    #[test]
    fn rejects_an_undocumented_bind_result() {
        assert_eq!(
            decode_bind_reply(&[0x03]),
            Err(Error::UnknownBindResult { code: 3 })
        );
    }

    #[test]
    fn recognises_the_bind_refusal_but_not_the_bind_reply() {
        let refusal = decode_short_frame(&[0x04, 0x04]);
        let reply = decode_short_frame(&[0x04, 0x01]);

        assert_eq!(
            (is_bind_refusal(&refusal), is_bind_refusal(&reply)),
            (true, false)
        );
    }

    #[test]
    fn reads_a_requested_challenge() {
        let payload = [&[0x0C, 0x01][..], &CODE.bytes].concat();

        assert_eq!(decode_encrypted_code(&payload), Ok(CODE));
    }

    #[test]
    fn answers_the_challenge_with_its_second_half_and_the_xor_of_both() {
        assert_eq!(
            encrypted_auth_request(&CODE),
            vec![
                0x04, 0x05, 0x0C, 0x01, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB, 0x66, 0xA6, 0xAA, 0xEA,
                0xEE, 0xAE
            ]
        );
    }

    #[test]
    fn accepts_an_auth_reply_of_zero() {
        assert_eq!(decode_encrypted_auth_reply(&[0x00]), Ok(()));
    }

    #[test]
    fn surfaces_a_rejected_auth_reply() {
        assert_eq!(
            decode_encrypted_auth_reply(&[0x05]),
            Err(Error::AuthRejected { code: 5 })
        );
    }

    #[test]
    fn sets_time_with_weekday_and_india_in_whole_hours() {
        assert_eq!(
            set_time_request(EVENING, INDIA, TimeZoneFormat::WholeHours),
            vec![
                0x03, 0x01, 0xEA, 0x07, 0x0B, 0x1D, 0x13, 0x1E, 0x0F, 0x06, 0x00, 0x00, 0x00, 0x00,
                0x05, 0x00
            ]
        );
    }

    #[test]
    fn sets_india_in_hundredths_of_an_hour() {
        assert_eq!(
            set_time_request(EVENING, INDIA, TimeZoneFormat::Hundredths)[ZONE_FIELD..],
            550_u16.to_le_bytes()
        );
    }

    #[test]
    fn sets_a_west_zone_in_whole_hours_after_the_west_bias() {
        assert_eq!(
            set_time_request(EVENING, NEWFOUNDLAND, TimeZoneFormat::WholeHours)[ZONE_FIELD..],
            15_u16.to_le_bytes()
        );
    }

    #[test]
    fn sets_a_west_zone_in_hundredths_after_the_west_bias() {
        assert_eq!(
            set_time_request(EVENING, NEWFOUNDLAND, TimeZoneFormat::Hundredths)[ZONE_FIELD..],
            1550_u16.to_le_bytes()
        );
    }

    #[test]
    fn finds_no_extended_table_in_a_function_table_too_short_for_the_flag() {
        assert!(!has_extended_function_table(&[0xFF; 3]));
    }

    #[test]
    fn reads_whole_hours_from_an_extended_table_too_short_for_the_flag() {
        assert_eq!(decode_time_zone_format(&[0xFF]), TimeZoneFormat::WholeHours);
    }

    #[test]
    fn decodes_basic_info() {
        let payload = [0x34, 0x12, 0x05, 0x00, 0x01, 0x55, 0x01];

        assert_eq!(
            decode_basic_info(&payload),
            Ok(BasicInfo {
                device_id: 0x1234,
                firmware_version: 5,
                battery_status: BatteryStatus::Charging,
                battery_percent: 85,
                paired: true,
            })
        );
    }

    #[test]
    fn maps_every_documented_battery_status() {
        let statuses: Vec<BatteryStatus> = (0..=4).map(BatteryStatus::from).collect();

        assert_eq!(
            statuses,
            vec![
                BatteryStatus::Normal,
                BatteryStatus::Charging,
                BatteryStatus::Full,
                BatteryStatus::Low,
                BatteryStatus::Other(4)
            ]
        );
    }

    #[test]
    fn decodes_battery_info() {
        let payload = [
            0x00, 0x10, 0x0F, 0x00, 0x50, 0xEA, 0x07, 0x0B, 0x1C, 0x16, 0x2D, 0x05,
        ];

        assert_eq!(
            decode_battery_info(&payload),
            Ok(BatteryInfo {
                level_percent: 80,
                raw_voltage: 0x0F10,
                last_charged_at: LocalDateTime {
                    year: 2026,
                    month: 11,
                    day: 28,
                    hour: 22,
                    minute: 45,
                    second: 5,
                },
            })
        );
    }
}
