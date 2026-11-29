use super::{Error, encode_request};
use crate::time::{UnixSeconds, UtcOffset};

const FFI_SERVICE: &str = "ffi";
const U8_TYPE: u8 = 0x01;
const U16_TYPE: u8 = 0x02;
const U32_TYPE: u8 = 0x04;
const ARRAY_FLAG: u8 = 0x80;
const EDITABLE_FLAG: u8 = 0x40;
const ARRAY_HEADER_LENGTH: usize = 3;
const RETURN_LENGTH: usize = 5;
const LINK_UP: &str = "_link_up";
const DEVICE_INFO: &str = "_dev_info";
const PING: &str = "_ping";
const TIME_SYNC: &str = "time_sync";
const PING_ARGUMENT: u8 = 0xFF;
const PROPERTY_BUFFER_LENGTH: u16 = 32;
const MINUTES_PER_HOUR: i16 = 60;

/// One argument of an `ffi` call; an editable buffer travels empty and comes back filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiArgument<'a> {
    U8(u8),
    U16(u16),
    U32(u32),
    Bytes(&'a [u8]),
    EditableBytes(u16),
}

/// The C return value and the buffers the watch filled, in argument order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiResult {
    pub return_value: u32,
    pub edited: Vec<Vec<u8>>,
}

/// Watch properties `_dev_info` reads as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceProperty {
    BlockSize,
    ProtocolVersion,
    ZlibDecompress,
}

impl DeviceProperty {
    fn key(self) -> &'static [u8] {
        match self {
            DeviceProperty::BlockSize => b"udbd.mtu\0",
            DeviceProperty::ProtocolVersion => b"udbd.ver\0",
            DeviceProperty::ZlibDecompress => b"udbd.zlib.decompress\0",
        }
    }
}

/// An `ffi` service call: the function name as a byte array, then its arguments.
pub fn ffi_request(packet_id: u8, function: &str, arguments: &[FfiArgument<'_>]) -> Vec<u8> {
    let mut input = Vec::new();
    encode_argument(FfiArgument::Bytes(function.as_bytes()), &mut input);
    for argument in arguments {
        encode_argument(*argument, &mut input);
    }
    encode_request(packet_id, FFI_SERVICE, &input)
}

fn encode_argument(argument: FfiArgument<'_>, out: &mut Vec<u8>) {
    match argument {
        FfiArgument::U8(value) => out.extend_from_slice(&[U8_TYPE, value]),
        FfiArgument::U16(value) => {
            out.push(U16_TYPE);
            out.extend_from_slice(&value.to_le_bytes());
        }
        FfiArgument::U32(value) => {
            out.push(U32_TYPE);
            out.extend_from_slice(&value.to_le_bytes());
        }
        FfiArgument::Bytes(bytes) => {
            let length = u16::try_from(bytes.len()).expect("ffi arrays stay under 64 KiB");
            out.push(U8_TYPE | ARRAY_FLAG);
            out.extend_from_slice(&length.to_le_bytes());
            out.extend_from_slice(bytes);
        }
        FfiArgument::EditableBytes(length) => {
            out.push(U8_TYPE | ARRAY_FLAG | EDITABLE_FLAG);
            out.extend_from_slice(&length.to_le_bytes());
        }
    }
}

/// The first call on a new link; it opens the session on the watch.
pub fn link_up_request(packet_id: u8) -> Vec<u8> {
    ffi_request(packet_id, LINK_UP, &[])
}

pub fn device_property_request(packet_id: u8, property: DeviceProperty) -> Vec<u8> {
    ffi_request(
        packet_id,
        DEVICE_INFO,
        &[
            FfiArgument::Bytes(property.key()),
            FfiArgument::EditableBytes(PROPERTY_BUFFER_LENGTH),
        ],
    )
}

pub fn ping_request(packet_id: u8) -> Vec<u8> {
    ffi_request(packet_id, PING, &[FfiArgument::U8(PING_ARGUMENT)])
}

/// The clock call of firmware 2.4.0 and older: Unix time and whole UTC-offset hours.
pub fn legacy_time_sync_request(packet_id: u8, now: UnixSeconds, offset: UtcOffset) -> Vec<u8> {
    let offset_hours = i32::from(offset.minutes / MINUTES_PER_HOUR);
    ffi_request(
        packet_id,
        TIME_SYNC,
        &[
            FfiArgument::U32(now.0),
            FfiArgument::U32(u32::from_le_bytes(offset_hours.to_le_bytes())),
        ],
    )
}

/// `04 [return u32 LE]`, then `[type] [length u16 LE] [bytes]` per edited buffer; empty means the function was not found.
pub fn decode_ffi_result(output: &[u8]) -> Result<FfiResult, Error> {
    let [U32_TYPE, r0, r1, r2, r3, ..] = output else {
        return Err(Error::MissingReturnValue {
            length: output.len(),
        });
    };
    let mut rest = &output[RETURN_LENGTH..];
    let mut edited = Vec::new();
    while let [_, low, high, data @ ..] = rest {
        let length = usize::from(u16::from_le_bytes([*low, *high]));
        if data.len() < length {
            return Err(Error::ArgumentTooShort {
                length: data.len(),
                minimum: length,
            });
        }
        edited.push(data[..length].to_vec());
        rest = &data[length..];
    }
    if !rest.is_empty() {
        return Err(Error::ArgumentTooShort {
            length: rest.len(),
            minimum: ARRAY_HEADER_LENGTH,
        });
    }
    Ok(FfiResult {
        return_value: u32::from_le_bytes([*r0, *r1, *r2, *r3]),
        edited,
    })
}

/// The property text, or `None` when the watch does not know the key.
pub fn decode_device_property(output: &[u8]) -> Result<Option<String>, Error> {
    let result = decode_ffi_result(output)?;
    let text_length = result.return_value as usize;
    if text_length == 0 {
        return Ok(None);
    }
    let buffer = result.edited.first().map_or(&[][..], Vec::as_slice);
    let text = buffer.get(..text_length).ok_or(Error::ArgumentTooShort {
        length: buffer.len(),
        minimum: text_length,
    })?;
    String::from_utf8(text.to_vec())
        .map(Some)
        .map_err(|_| Error::TextNotUtf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK_SIZE_REPLY: [u8; 40] = [
        0x04, 0x03, 0x00, 0x00, 0x00, 0x81, 0x20, 0x00, 0x35, 0x31, 0x32, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];

    #[test]
    fn reproduces_the_documented_link_up_packet() {
        assert_eq!(
            link_up_request(0x00),
            vec![
                0x01, 0x00, 0x01, 0x00, 0x10, 0x66, 0x66, 0x69, 0x00, 0x01, 0x81, 0x08, 0x00, 0x5F,
                0x6C, 0x69, 0x6E, 0x6B, 0x5F, 0x75, 0x70
            ]
        );
    }

    #[test]
    fn asks_for_a_property_into_an_editable_32_byte_buffer() {
        assert_eq!(
            device_property_request(0x03, DeviceProperty::BlockSize),
            vec![
                0x01, 0x00, 0x01, 0x03, 0x10, 0x66, 0x66, 0x69, 0x00, 0x01, 0x81, 0x09, 0x00, 0x5F,
                0x64, 0x65, 0x76, 0x5F, 0x69, 0x6E, 0x66, 0x6F, 0x81, 0x09, 0x00, 0x75, 0x64, 0x62,
                0x64, 0x2E, 0x6D, 0x74, 0x75, 0x00, 0xC1, 0x20, 0x00
            ]
        );
    }

    #[test]
    fn names_every_property_key() {
        let keys = [
            DeviceProperty::BlockSize,
            DeviceProperty::ProtocolVersion,
            DeviceProperty::ZlibDecompress,
        ]
        .map(DeviceProperty::key);

        assert_eq!(
            keys,
            [
                &b"udbd.mtu\0"[..],
                &b"udbd.ver\0"[..],
                &b"udbd.zlib.decompress\0"[..]
            ]
        );
    }

    #[test]
    fn pings_with_a_single_u8_argument() {
        assert_eq!(
            ping_request(0x04),
            vec![
                0x01, 0x00, 0x01, 0x04, 0x10, 0x66, 0x66, 0x69, 0x00, 0x01, 0x81, 0x05, 0x00, 0x5F,
                0x70, 0x69, 0x6E, 0x67, 0x01, 0xFF
            ]
        );
    }

    #[test]
    fn sends_the_legacy_clock_as_two_u32_arguments() {
        assert_eq!(
            legacy_time_sync_request(0x05, UnixSeconds(1_795_939_200), UtcOffset { minutes: 330 }),
            vec![
                0x01, 0x00, 0x01, 0x05, 0x10, 0x66, 0x66, 0x69, 0x00, 0x01, 0x81, 0x09, 0x00, 0x74,
                0x69, 0x6D, 0x65, 0x5F, 0x73, 0x79, 0x6E, 0x63, 0x04, 0x80, 0xDB, 0x0B, 0x6B, 0x04,
                0x05, 0x00, 0x00, 0x00
            ]
        );
    }

    #[test]
    fn sends_a_negative_offset_in_twos_complement() {
        let request = legacy_time_sync_request(0x05, UnixSeconds(0), UtcOffset { minutes: -240 });

        assert_eq!(request[28..], [0xFC, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn encodes_a_u16_argument_little_endian() {
        let request = ffi_request(0x00, "f", &[FfiArgument::U16(0x1234)]);

        assert_eq!(request[14..], [0x02, 0x34, 0x12]);
    }

    #[test]
    fn reads_the_return_value_and_the_edited_buffer() {
        let result = decode_ffi_result(&BLOCK_SIZE_REPLY);

        assert_eq!(
            result.map(|result| (result.return_value, result.edited[0][..3].to_vec())),
            Ok((3, b"512".to_vec()))
        );
    }

    #[test]
    fn reads_the_property_text() {
        assert_eq!(
            decode_device_property(&BLOCK_SIZE_REPLY),
            Ok(Some("512".to_owned()))
        );
    }

    #[test]
    fn reads_an_unknown_property_as_none() {
        assert_eq!(
            decode_device_property(&[0x04, 0x00, 0x00, 0x00, 0x00, 0x81, 0x00, 0x00]),
            Ok(None)
        );
    }

    #[test]
    fn rejects_property_text_longer_than_its_buffer() {
        assert_eq!(
            decode_device_property(&[0x04, 0x03, 0x00, 0x00, 0x00, 0x81, 0x02, 0x00, 0x35, 0x31]),
            Err(Error::ArgumentTooShort {
                length: 2,
                minimum: 3
            })
        );
    }

    #[test]
    fn rejects_property_text_that_is_not_utf8() {
        assert_eq!(
            decode_device_property(&[0x04, 0x01, 0x00, 0x00, 0x00, 0x81, 0x01, 0x00, 0xFF]),
            Err(Error::TextNotUtf8)
        );
    }

    #[test]
    fn rejects_an_empty_result_as_a_missing_function() {
        assert_eq!(
            decode_ffi_result(&[]),
            Err(Error::MissingReturnValue { length: 0 })
        );
    }

    #[test]
    fn rejects_an_edited_buffer_cut_short() {
        assert_eq!(
            decode_ffi_result(&[0x04, 0x00, 0x00, 0x00, 0x00, 0x81, 0x04, 0x00, 0x01]),
            Err(Error::ArgumentTooShort {
                length: 1,
                minimum: 4
            })
        );
    }

    #[test]
    fn rejects_a_dangling_argument_header() {
        assert_eq!(
            decode_ffi_result(&[0x04, 0x00, 0x00, 0x00, 0x00, 0x81, 0x04]),
            Err(Error::ArgumentTooShort {
                length: 2,
                minimum: 3
            })
        );
    }
}
