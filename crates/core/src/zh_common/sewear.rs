use super::Error;
use crate::protobuf::{
    Field, decode_fields, encode_bytes_field, encode_sint32_field, encode_varint_field, find_bytes,
    find_varint,
};
use crate::time::{LocalDateTime, UnixSeconds, UtcOffset};

const CAPACITY_FIELD: u32 = 1;
const CHARGE_STATUS_FIELD: u32 = 2;
const TIME_SET_FIELD: u32 = 1;
const TIMESTAMP_FIELD: u32 = 1;
const OFFSET_FIELD: u32 = 2;
const YEAR_FIELD: u32 = 1;
const MONTH_FIELD: u32 = 2;
const DAY_FIELD: u32 = 3;
const HOUR_FIELD: u32 = 4;
const MINUTE_FIELD: u32 = 5;
const SECOND_FIELD: u32 = 6;
const MINUTES_PER_QUARTER_HOUR: i16 = 15;
const SERIES_VALUE_LENGTH: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeState {
    Unknown,
    Charging,
    NotCharging,
    Full,
}

impl From<u64> for ChargeState {
    fn from(code: u64) -> Self {
        match code {
            1 => ChargeState::Charging,
            2 => ChargeState::NotCharging,
            3 => ChargeState::Full,
            _ => ChargeState::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    pub percent: u8,
    pub charge: ChargeState,
}

/// `SEDeviceBatteryStatus`: the capacity in percent and the charge state.
pub(crate) fn battery_status(fields: &[Field<'_>]) -> Result<BatteryStatus, Error> {
    Ok(BatteryStatus {
        percent: number(fields, CAPACITY_FIELD, "capacity")?,
        charge: ChargeState::from(find_varint(fields, CHARGE_STATUS_FIELD).unwrap_or(0)),
    })
}

/// `SESystemTime` with a time set: the current time and the UTC offset in quarter hours.
pub(crate) fn system_time_message(now: UnixSeconds, offset: UtcOffset) -> Vec<u8> {
    let mut time_set = Vec::new();
    encode_varint_field(TIMESTAMP_FIELD, u64::from(now.0), &mut time_set);
    let quarter_hours = i32::from(offset.minutes / MINUTES_PER_QUARTER_HOUR);
    encode_sint32_field(OFFSET_FIELD, quarter_hours, &mut time_set);
    let mut system_time = Vec::new();
    encode_bytes_field(TIME_SET_FIELD, &time_set, &mut system_time);
    system_time
}

/// `SETime`: year, month, day, hour, minute and second as fields 1 to 6.
pub(crate) fn decode_time(fields: &[Field<'_>]) -> Result<LocalDateTime, Error> {
    Ok(LocalDateTime {
        year: number(fields, YEAR_FIELD, "year")?,
        month: number(fields, MONTH_FIELD, "month")?,
        day: number(fields, DAY_FIELD, "day")?,
        hour: number(fields, HOUR_FIELD, "hour")?,
        minute: number(fields, MINUTE_FIELD, "minute")?,
        second: number(fields, SECOND_FIELD, "second")?,
    })
}

/// Reads an unsigned field, absent meaning zero as in proto3, into the narrower type.
pub(crate) fn number<T: TryFrom<u64>>(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<T, Error> {
    let value = find_varint(fields, field_number).unwrap_or(0);
    T::try_from(value).map_err(|_| Error::ValueOutOfRange { field: name, value })
}

/// Unsigned 16-bit big-endian values packed in a bytes field.
pub(crate) fn big_endian_series(
    fields: &[Field<'_>],
    number: u32,
    name: &'static str,
) -> Result<Vec<u16>, Error> {
    let bytes = find_bytes(fields, number).unwrap_or_default();
    if !bytes.len().is_multiple_of(SERIES_VALUE_LENGTH) {
        return Err(Error::OddSeriesLength {
            field: name,
            length: bytes.len(),
        });
    }
    let (values, _) = bytes.as_chunks::<SERIES_VALUE_LENGTH>();
    Ok(values
        .iter()
        .map(|value| u16::from_be_bytes(*value))
        .collect())
}

pub(crate) fn nested<'a>(
    fields: &[Field<'a>],
    number: u32,
    name: &'static str,
) -> Result<Vec<Field<'a>>, Error> {
    let bytes = find_bytes(fields, number).ok_or(Error::MissingField { field: name })?;
    Ok(decode_fields(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_the_other_charge_codes() {
        let states: Vec<ChargeState> = [0, 2, 3, 9].into_iter().map(ChargeState::from).collect();

        assert_eq!(
            states,
            vec![
                ChargeState::Unknown,
                ChargeState::NotCharging,
                ChargeState::Full,
                ChargeState::Unknown
            ]
        );
    }
}
