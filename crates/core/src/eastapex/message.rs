use super::{Error, Frame, encode_frame};
use crate::protobuf::{Field, decode_fields, encode_varint_field, find_bytes, find_varint};

/// Frames a command whose protobuf is a handful of fields, far below the frame limit.
pub(super) fn command_frame(command: u16, message: &[u8]) -> Vec<u8> {
    encode_frame(command, message).expect("a short message always fits a frame")
}

/// proto3 leaves zero values out, as the vendor SDK does.
pub(super) fn encode_uint(number: u32, value: u64, out: &mut Vec<u8>) {
    if value == 0 {
        return;
    }
    encode_varint_field(number, value, out);
}

/// The protobuf fields of a frame, once its command is the one expected.
pub(super) fn message_fields(frame: &Frame, expected: u16) -> Result<Vec<Field<'_>>, Error> {
    if frame.command != expected {
        return Err(Error::UnexpectedCommand {
            expected,
            actual: frame.command,
        });
    }
    Ok(decode_fields(&frame.payload)?)
}

/// Reads an unsigned field, absent meaning zero as in proto3, into the narrower type.
pub(super) fn number<T: TryFrom<u64>>(
    fields: &[Field<'_>],
    field_number: u32,
    name: &'static str,
) -> Result<T, Error> {
    let value = find_varint(fields, field_number).unwrap_or(0);
    T::try_from(value).map_err(|_| Error::ValueOutOfRange { field: name, value })
}

pub(super) fn text(fields: &[Field<'_>], field_number: u32) -> String {
    String::from_utf8_lossy(find_bytes(fields, field_number).unwrap_or_default()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_frame_with_another_command() {
        let frame = Frame {
            command: 9,
            payload: vec![],
        };

        assert_eq!(
            message_fields(&frame, 3),
            Err(Error::UnexpectedCommand {
                expected: 3,
                actual: 9
            })
        );
    }

    #[test]
    fn reports_a_malformed_protobuf() {
        let frame = Frame {
            command: 3,
            payload: vec![0x08],
        };

        assert_eq!(
            message_fields(&frame, 3),
            Err(Error::Protobuf(crate::protobuf::Error::Truncated))
        );
    }

    #[test]
    fn rejects_a_value_wider_than_the_field_type() {
        let fields = decode_fields(&[0x10, 0xAC, 0x02]).unwrap();

        assert_eq!(
            number::<u8>(&fields, 2, "level"),
            Err(Error::ValueOutOfRange {
                field: "level",
                value: 300
            })
        );
    }
}
