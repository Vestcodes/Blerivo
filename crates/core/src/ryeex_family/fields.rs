use super::Error;
use crate::protobuf::{Field, find_all_varints, find_bytes, find_varint};

/// An unsigned field, absent meaning zero, narrowed to the type the facts give it.
pub(crate) fn number<T: TryFrom<u64>>(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<T, Error> {
    narrow(find_varint(fields, field_number).unwrap_or(0), name)
}

/// A repeated unsigned field, packed or not, each value narrowed to `u32`.
pub(crate) fn numbers(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<Vec<u32>, Error> {
    find_all_varints(fields, field_number)?
        .into_iter()
        .map(|value| narrow(value, name))
        .collect()
}

/// An `int32`, which protobuf sign-extends to ten bytes when negative.
pub(crate) fn int32(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<i32, Error> {
    let value = find_varint(fields, field_number).unwrap_or(0);
    i32::try_from(value as i64).map_err(|_| Error::ValueOutOfRange { field: name, value })
}

/// A repeated `int32`, packed or not, each negative value sign-extended to ten bytes on the wire.
pub(crate) fn int32s(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<Vec<i32>, Error> {
    find_all_varints(fields, field_number)?
        .into_iter()
        .map(|value| {
            i32::try_from(value as i64).map_err(|_| Error::ValueOutOfRange { field: name, value })
        })
        .collect()
}

pub(crate) fn text(fields: &[Field<'_>], field_number: u32) -> String {
    String::from_utf8_lossy(find_bytes(fields, field_number).unwrap_or_default()).into_owned()
}

pub(crate) fn bytes(fields: &[Field<'_>], field_number: u32) -> Vec<u8> {
    find_bytes(fields, field_number)
        .unwrap_or_default()
        .to_vec()
}

pub(crate) fn narrow<T: TryFrom<u64>>(value: u64, name: &'static str) -> Result<T, Error> {
    T::try_from(value).map_err(|_| Error::ValueOutOfRange { field: name, value })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protobuf::decode_fields;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn reads_a_negative_int32() {
        let bytes = hex("38ffffffffffffffffff01");
        let fields = decode_fields(&bytes).unwrap();

        assert_eq!(int32(&fields, 7, "check_status"), Ok(-1));
    }

    #[test]
    fn rejects_an_int32_beyond_32_bits() {
        let bytes = hex("388080808010");
        let fields = decode_fields(&bytes).unwrap();

        assert_eq!(
            int32(&fields, 7, "check_status"),
            Err(Error::ValueOutOfRange {
                field: "check_status",
                value: 4_294_967_296
            })
        );
    }

    #[test]
    fn rejects_a_number_wider_than_its_type() {
        let bytes = hex("08808004");
        let fields = decode_fields(&bytes).unwrap();

        assert_eq!(
            number::<u16>(&fields, 1, "session_id"),
            Err(Error::ValueOutOfRange {
                field: "session_id",
                value: 65_536
            })
        );
    }

    #[test]
    fn reads_an_absent_number_as_zero() {
        assert_eq!(number::<u32>(&[], 1, "total"), Ok(0));
    }
}
