//! Minimal protobuf wire format: just enough to read and write the messages wearables send.

use std::fmt;

const WIRE_TYPE_BITS: u32 = 3;
const WIRE_TYPE_MASK: u64 = 0b111;
const VARINT_PAYLOAD_BITS: u32 = 7;
const VARINT_CONTINUATION: u8 = 0x80;
const MAX_VARINT_BYTES: usize = 10;
const VARINT: u8 = 0;
const FIXED64: u8 = 1;
const LENGTH_DELIMITED: u8 = 2;
const FIXED32: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireValue<'a> {
    Varint(u64),
    Fixed64(u64),
    LengthDelimited(&'a [u8]),
    Fixed32(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field<'a> {
    pub number: u32,
    pub value: WireValue<'a>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Truncated,
    VarintTooLong,
    UnsupportedWireType { wire_type: u8 },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Truncated => write!(formatter, "protobuf message ends mid-field"),
            Error::VarintTooLong => write!(formatter, "varint is longer than ten bytes"),
            Error::UnsupportedWireType { wire_type } => {
                write!(formatter, "wire type {wire_type} is not supported")
            }
        }
    }
}

impl std::error::Error for Error {}

pub fn decode_fields(bytes: &[u8]) -> Result<Vec<Field<'_>>, Error> {
    let mut fields = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (key, after_key) = read_varint(rest)?;
        let number = (key >> WIRE_TYPE_BITS) as u32;
        let (value, after_value) = read_value((key & WIRE_TYPE_MASK) as u8, after_key)?;
        fields.push(Field { number, value });
        rest = after_value;
    }
    Ok(fields)
}

/// The last occurrence wins, as protobuf specifies for repeated scalar fields read as singular.
pub fn find_varint(fields: &[Field<'_>], number: u32) -> Option<u64> {
    fields.iter().rev().find_map(|field| match field.value {
        WireValue::Varint(value) if field.number == number => Some(value),
        _ => None,
    })
}

/// Repeated scalars arrive one field each or, when packed, as one length-delimited run of varints.
pub fn find_all_varints(fields: &[Field<'_>], number: u32) -> Result<Vec<u64>, Error> {
    let mut values = Vec::new();
    for field in fields.iter().filter(|field| field.number == number) {
        match field.value {
            WireValue::Varint(value) => values.push(value),
            WireValue::LengthDelimited(packed) => values.extend(read_packed_varints(packed)?),
            WireValue::Fixed64(_) | WireValue::Fixed32(_) => {}
        }
    }
    Ok(values)
}

/// Undoes the zig-zag encoding of a `sint32`.
pub fn find_sint32(fields: &[Field<'_>], number: u32) -> Option<i32> {
    find_varint(fields, number).map(|value| {
        let zigzag = value as u32;
        ((zigzag >> 1) as i32) ^ -((zigzag & 1) as i32)
    })
}

/// A `fixed32`, `sfixed32` or `float` as its raw little-endian bits.
pub fn find_fixed32(fields: &[Field<'_>], number: u32) -> Option<u32> {
    fields.iter().rev().find_map(|field| match field.value {
        WireValue::Fixed32(value) if field.number == number => Some(value),
        _ => None,
    })
}

pub fn find_bytes<'a>(fields: &[Field<'a>], number: u32) -> Option<&'a [u8]> {
    fields.iter().rev().find_map(|field| match field.value {
        WireValue::LengthDelimited(bytes) if field.number == number => Some(bytes),
        _ => None,
    })
}

pub fn encode_varint_field(number: u32, value: u64, out: &mut Vec<u8>) {
    encode_varint(u64::from(number) << WIRE_TYPE_BITS | u64::from(VARINT), out);
    encode_varint(value, out);
}

/// `sint32` uses zig-zag encoding so small negative numbers stay short.
pub fn encode_sint32_field(number: u32, value: i32, out: &mut Vec<u8>) {
    let zigzag = ((value << 1) ^ (value >> 31)) as u32;
    encode_varint_field(number, u64::from(zigzag), out);
}

/// `int32` sign-extends to 64 bits, so a negative value takes ten bytes.
pub fn encode_int32_field(number: u32, value: i32, out: &mut Vec<u8>) {
    encode_varint_field(number, i64::from(value) as u64, out);
}

/// Writes a `fixed32`, `sfixed32` or `float` from its raw bits, little-endian.
pub fn encode_fixed32_field(number: u32, value: u32, out: &mut Vec<u8>) {
    encode_varint(
        u64::from(number) << WIRE_TYPE_BITS | u64::from(FIXED32),
        out,
    );
    out.extend_from_slice(&value.to_le_bytes());
}

pub fn find_all_bytes<'a>(fields: &[Field<'a>], number: u32) -> Vec<&'a [u8]> {
    fields
        .iter()
        .filter_map(|field| match field.value {
            WireValue::LengthDelimited(bytes) if field.number == number => Some(bytes),
            _ => None,
        })
        .collect()
}

pub fn encode_bytes_field(number: u32, bytes: &[u8], out: &mut Vec<u8>) {
    encode_varint(
        u64::from(number) << WIRE_TYPE_BITS | u64::from(LENGTH_DELIMITED),
        out,
    );
    encode_varint(bytes.len() as u64, out);
    out.extend_from_slice(bytes);
}

fn encode_varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= u64::from(VARINT_CONTINUATION) {
        out.push((value as u8) | VARINT_CONTINUATION);
        value >>= VARINT_PAYLOAD_BITS;
    }
    out.push(value as u8);
}

fn read_varint(bytes: &[u8]) -> Result<(u64, &[u8]), Error> {
    let mut value = 0u64;
    for (index, &byte) in bytes.iter().enumerate().take(MAX_VARINT_BYTES) {
        value |= u64::from(byte & !VARINT_CONTINUATION) << (VARINT_PAYLOAD_BITS * index as u32);
        if byte & VARINT_CONTINUATION == 0 {
            return Ok((value, &bytes[index + 1..]));
        }
    }
    if bytes.len() >= MAX_VARINT_BYTES {
        Err(Error::VarintTooLong)
    } else {
        Err(Error::Truncated)
    }
}

fn read_packed_varints(mut bytes: &[u8]) -> Result<Vec<u64>, Error> {
    let mut values = Vec::new();
    while !bytes.is_empty() {
        let (value, rest) = read_varint(bytes)?;
        values.push(value);
        bytes = rest;
    }
    Ok(values)
}

fn read_value(wire_type: u8, bytes: &[u8]) -> Result<(WireValue<'_>, &[u8]), Error> {
    match wire_type {
        VARINT => read_varint(bytes).map(|(value, rest)| (WireValue::Varint(value), rest)),
        FIXED64 => split(bytes, 8).map(|(value, rest)| {
            let value = u64::from_le_bytes(value.try_into().expect("split returned 8 bytes"));
            (WireValue::Fixed64(value), rest)
        }),
        LENGTH_DELIMITED => {
            let (length, rest) = read_varint(bytes)?;
            let length = usize::try_from(length).map_err(|_| Error::Truncated)?;
            split(rest, length).map(|(value, rest)| (WireValue::LengthDelimited(value), rest))
        }
        FIXED32 => split(bytes, 4).map(|(value, rest)| {
            let value = u32::from_le_bytes(value.try_into().expect("split returned 4 bytes"));
            (WireValue::Fixed32(value), rest)
        }),
        other => Err(Error::UnsupportedWireType { wire_type: other }),
    }
}

fn split(bytes: &[u8], length: usize) -> Result<(&[u8], &[u8]), Error> {
    bytes.split_at_checked(length).ok_or(Error::Truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_a_varint_field_across_continuation_bytes() {
        let mut out = Vec::new();
        encode_varint_field(1, 150, &mut out);

        assert_eq!(out, vec![0x08, 0x96, 0x01]);
    }

    #[test]
    fn encodes_a_length_delimited_field() {
        let mut out = Vec::new();
        encode_bytes_field(3, &[0x08, 0x01], &mut out);

        assert_eq!(out, vec![0x1A, 0x02, 0x08, 0x01]);
    }

    #[test]
    fn zigzag_encodes_a_negative_sint32() {
        let mut out = Vec::new();
        encode_sint32_field(2, -14, &mut out);

        assert_eq!(out, vec![0x10, 0x1B]);
    }

    #[test]
    fn sign_extends_a_negative_int32_to_ten_bytes() {
        let mut out = Vec::new();
        encode_int32_field(3, -1, &mut out);

        assert_eq!(
            out,
            vec![
                0x18, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01
            ]
        );
    }

    #[test]
    fn encodes_a_fixed32_field_little_endian() {
        let mut out = Vec::new();
        encode_fixed32_field(3, 1.0f32.to_bits(), &mut out);

        assert_eq!(out, vec![0x1D, 0x00, 0x00, 0x80, 0x3F]);
    }

    #[test]
    fn finds_the_last_fixed32_with_a_field_number() {
        let fields = decode_fields(&[0x2D, 1, 0, 0, 0, 0x2D, 2, 0, 0, 0]).unwrap();

        assert_eq!(find_fixed32(&fields, 5), Some(2));
    }

    #[test]
    fn zigzag_decodes_a_negative_sint32() {
        let fields = decode_fields(&[0x10, 0x1B]).unwrap();

        assert_eq!(find_sint32(&fields, 2), Some(-14));
    }

    #[test]
    fn collects_unpacked_and_packed_repeated_varints_in_order() {
        let fields =
            decode_fields(&[0x08, 0x01, 0x10, 0x07, 0x0A, 0x03, 0x02, 0x96, 0x01]).unwrap();

        assert_eq!(find_all_varints(&fields, 1), Ok(vec![1, 2, 150]));
    }

    #[test]
    fn rejects_a_packed_run_that_ends_mid_varint() {
        let fields = decode_fields(&[0x0A, 0x01, 0x80]).unwrap();

        assert_eq!(find_all_varints(&fields, 1), Err(Error::Truncated));
    }

    #[test]
    fn finds_every_repeated_bytes_field_in_order() {
        let fields = decode_fields(&[0x0A, 0x01, 0xAA, 0x10, 0x01, 0x0A, 0x01, 0xBB]).unwrap();

        assert_eq!(find_all_bytes(&fields, 1), vec![&[0xAA][..], &[0xBB][..]]);
    }

    #[test]
    fn decodes_varint_length_delimited_and_fixed_fields() {
        let bytes = [
            0x08, 0x96, 0x01, 0x1A, 0x01, 0xAA, 0x21, 1, 0, 0, 0, 0, 0, 0, 0, 0x2D, 2, 0, 0, 0,
        ];

        assert_eq!(
            decode_fields(&bytes),
            Ok(vec![
                Field {
                    number: 1,
                    value: WireValue::Varint(150)
                },
                Field {
                    number: 3,
                    value: WireValue::LengthDelimited(&[0xAA])
                },
                Field {
                    number: 4,
                    value: WireValue::Fixed64(1)
                },
                Field {
                    number: 5,
                    value: WireValue::Fixed32(2)
                },
            ])
        );
    }

    #[test]
    fn finds_the_last_varint_with_a_field_number() {
        let fields = decode_fields(&[0x08, 0x01, 0x10, 0x05, 0x08, 0x02]).unwrap();

        assert_eq!(find_varint(&fields, 1), Some(2));
    }

    #[test]
    fn finds_the_bytes_of_a_nested_message() {
        let fields = decode_fields(&[0x08, 0x21, 0x22, 0x02, 0x12, 0x00]).unwrap();

        assert_eq!(find_bytes(&fields, 4), Some(&[0x12, 0x00][..]));
    }

    #[test]
    fn rejects_a_length_running_past_the_end() {
        assert_eq!(decode_fields(&[0x1A, 0x05, 0xAA]), Err(Error::Truncated));
    }

    #[test]
    fn rejects_a_varint_longer_than_ten_bytes() {
        let mut bytes = vec![0x08];
        bytes.extend([0xFF; 10]);

        assert_eq!(decode_fields(&bytes), Err(Error::VarintTooLong));
    }

    #[test]
    fn rejects_the_deprecated_group_wire_types() {
        assert_eq!(
            decode_fields(&[0x0B]),
            Err(Error::UnsupportedWireType { wire_type: 3 })
        );
    }
}
