use super::Error;
use crate::protobuf::{Field, decode_fields, find_bytes, find_varint};

pub(super) const OPERATE_FIELD: u32 = 1;
pub(super) const INQUIRE: u64 = 1;
pub(super) const SET: u64 = 2;

/// An optional proto2 number field, narrowed to the type its schema declares.
pub(super) fn optional_number<T: TryFrom<u64>>(
    fields: &[Field<'_>],
    number: u32,
) -> Result<Option<T>, Error> {
    find_varint(fields, number)
        .map(|value| T::try_from(value).map_err(|_| Error::FieldOutOfRange { number, value }))
        .transpose()
}

/// A number field the message cannot do without.
pub(super) fn required_number<T: TryFrom<u64>>(
    fields: &[Field<'_>],
    number: u32,
) -> Result<T, Error> {
    optional_number(fields, number)?.ok_or(Error::MissingField { number })
}

pub(super) fn optional_message<'a>(
    fields: &[Field<'a>],
    number: u32,
) -> Result<Option<Vec<Field<'a>>>, Error> {
    find_bytes(fields, number)
        .map(decode_fields)
        .transpose()
        .map_err(Error::from)
}
