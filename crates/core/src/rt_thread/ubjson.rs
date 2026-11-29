use super::Error;

const NULL: u8 = b'Z';
const NO_OP: u8 = b'N';
const TRUE: u8 = b'T';
const FALSE: u8 = b'F';
const INT8: u8 = b'i';
const UINT8: u8 = b'U';
const INT16: u8 = b'I';
const INT32: u8 = b'l';
const INT64: u8 = b'L';
const FLOAT32: u8 = b'd';
const FLOAT64: u8 = b'D';
const HIGH_PRECISION: u8 = b'H';
const CHAR: u8 = b'C';
const STRING: u8 = b'S';
const ARRAY_START: u8 = b'[';
const ARRAY_END: u8 = b']';
const OBJECT_START: u8 = b'{';
const OBJECT_END: u8 = b'}';
const CONTAINER_TYPE: u8 = b'$';
const CONTAINER_COUNT: u8 = b'#';
const MAX_DEPTH: usize = 64;

/// A UBJSON (draft 12) value; objects keep their member order.
#[derive(Debug, Clone, PartialEq)]
pub enum Ubjson {
    Null,
    Bool(bool),
    Integer(i64),
    Float(f64),
    String(String),
    Bytes(Vec<u8>),
    Array(Vec<Ubjson>),
    Object(Vec<(String, Ubjson)>),
}

impl Ubjson {
    pub fn object(members: Vec<(&str, Ubjson)>) -> Ubjson {
        Ubjson::Object(
            members
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> Option<&Ubjson> {
        match self {
            Ubjson::Object(members) => members
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Ubjson::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Ubjson::String(text) => Some(text),
            _ => None,
        }
    }
}

/// Encodes as py-ubjson does: the smallest integer type, f64 floats, byte strings as typed U arrays.
pub fn encode_ubjson(value: &Ubjson) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(value, &mut out);
    out
}

fn write_value(value: &Ubjson, out: &mut Vec<u8>) {
    match value {
        Ubjson::Null => out.push(NULL),
        Ubjson::Bool(true) => out.push(TRUE),
        Ubjson::Bool(false) => out.push(FALSE),
        Ubjson::Integer(number) => write_integer(*number, out),
        Ubjson::Float(number) => {
            out.push(FLOAT64);
            out.extend_from_slice(&number.to_be_bytes());
        }
        Ubjson::String(text) => {
            out.push(STRING);
            write_length_prefixed(text.as_bytes(), out);
        }
        Ubjson::Bytes(bytes) => {
            out.extend_from_slice(&[ARRAY_START, CONTAINER_TYPE, UINT8, CONTAINER_COUNT]);
            write_length_prefixed(bytes, out);
        }
        Ubjson::Array(items) => {
            out.push(ARRAY_START);
            items.iter().for_each(|item| write_value(item, out));
            out.push(ARRAY_END);
        }
        Ubjson::Object(members) => {
            out.push(OBJECT_START);
            for (key, member) in members {
                write_length_prefixed(key.as_bytes(), out);
                write_value(member, out);
            }
            out.push(OBJECT_END);
        }
    }
}

fn write_length_prefixed(bytes: &[u8], out: &mut Vec<u8>) {
    let length = i64::try_from(bytes.len()).expect("a buffer length fits i64");
    write_integer(length, out);
    out.extend_from_slice(bytes);
}

fn write_integer(number: i64, out: &mut Vec<u8>) {
    if let Ok(byte) = u8::try_from(number) {
        out.extend_from_slice(&[UINT8, byte]);
    } else if let Ok(small) = i8::try_from(number) {
        out.push(INT8);
        out.extend_from_slice(&small.to_be_bytes());
    } else if let Ok(short) = i16::try_from(number) {
        out.push(INT16);
        out.extend_from_slice(&short.to_be_bytes());
    } else if let Ok(word) = i32::try_from(number) {
        out.push(INT32);
        out.extend_from_slice(&word.to_be_bytes());
    } else {
        out.push(INT64);
        out.extend_from_slice(&number.to_be_bytes());
    }
}

pub fn decode_ubjson(bytes: &[u8]) -> Result<Ubjson, Error> {
    let mut reader = Reader { bytes, position: 0 };
    let value = reader.value(0)?;
    if reader.position != bytes.len() {
        return Err(Error::UbjsonTrailingBytes {
            count: bytes.len() - reader.position,
        });
    }
    Ok(value)
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Reader<'_> {
    fn value(&mut self, depth: usize) -> Result<Ubjson, Error> {
        let mut marker = self.byte()?;
        while marker == NO_OP {
            marker = self.byte()?;
        }
        self.typed_value(marker, depth)
    }

    fn typed_value(&mut self, marker: u8, depth: usize) -> Result<Ubjson, Error> {
        match marker {
            NULL => Ok(Ubjson::Null),
            TRUE => Ok(Ubjson::Bool(true)),
            FALSE => Ok(Ubjson::Bool(false)),
            INT8 | UINT8 | INT16 | INT32 | INT64 => self.integer(marker).map(Ubjson::Integer),
            FLOAT32 => Ok(Ubjson::Float(f64::from(f32::from_be_bytes(self.array()?)))),
            FLOAT64 => Ok(Ubjson::Float(f64::from_be_bytes(self.array()?))),
            CHAR => Ok(Ubjson::String(char::from(self.byte()?).to_string())),
            STRING | HIGH_PRECISION => self.string().map(Ubjson::String),
            ARRAY_START => self.container_array(depth + 1),
            OBJECT_START => self.container_object(depth + 1),
            marker => Err(Error::UbjsonUnknownMarker { marker }),
        }
    }

    fn container_array(&mut self, depth: usize) -> Result<Ubjson, Error> {
        check_depth(depth)?;
        match self.container_header()? {
            (Some(UINT8), Some(count)) => Ok(Ubjson::Bytes(self.take(count)?.to_vec())),
            (Some(item_type), Some(count)) => (0..count)
                .map(|_| self.typed_value(item_type, depth))
                .collect::<Result<_, _>>()
                .map(Ubjson::Array),
            (None, Some(count)) => (0..count)
                .map(|_| self.value(depth))
                .collect::<Result<_, _>>()
                .map(Ubjson::Array),
            (_, None) => {
                let mut items = Vec::new();
                while self.peek()? != ARRAY_END {
                    items.push(self.value(depth)?);
                }
                self.position += 1;
                Ok(Ubjson::Array(items))
            }
        }
    }

    fn container_object(&mut self, depth: usize) -> Result<Ubjson, Error> {
        check_depth(depth)?;
        let (member_type, count) = self.container_header()?;
        let mut members = Vec::new();
        while !self.object_done(count, members.len())? {
            let key = self.key()?;
            let value = match member_type {
                Some(marker) => self.typed_value(marker, depth)?,
                None => self.value(depth)?,
            };
            members.push((key, value));
        }
        if count.is_none() {
            self.position += 1;
        }
        Ok(Ubjson::Object(members))
    }

    fn object_done(&self, count: Option<usize>, read: usize) -> Result<bool, Error> {
        match count {
            Some(count) => Ok(read == count),
            None => Ok(self.peek()? == OBJECT_END),
        }
    }

    /// An optional `$type` and `#count` after a container start.
    fn container_header(&mut self) -> Result<(Option<u8>, Option<usize>), Error> {
        let item_type = if self.peek()? == CONTAINER_TYPE {
            self.position += 1;
            Some(self.byte()?)
        } else {
            None
        };
        let count = if self.peek()? == CONTAINER_COUNT {
            self.position += 1;
            Some(self.length()?)
        } else if item_type.is_some() {
            return Err(Error::UbjsonTypeWithoutCount);
        } else {
            None
        };
        Ok((item_type, count))
    }

    fn key(&mut self) -> Result<String, Error> {
        self.string()
    }

    fn string(&mut self) -> Result<String, Error> {
        let length = self.length()?;
        String::from_utf8(self.take(length)?.to_vec()).map_err(|_| Error::TextNotUtf8)
    }

    fn length(&mut self) -> Result<usize, Error> {
        let marker = self.byte()?;
        let length = self.integer(marker)?;
        usize::try_from(length).map_err(|_| Error::UbjsonNegativeLength { length })
    }

    fn integer(&mut self, marker: u8) -> Result<i64, Error> {
        match marker {
            INT8 => Ok(i64::from(i8::from_be_bytes(self.array()?))),
            UINT8 => Ok(i64::from(self.byte()?)),
            INT16 => Ok(i64::from(i16::from_be_bytes(self.array()?))),
            INT32 => Ok(i64::from(i32::from_be_bytes(self.array()?))),
            INT64 => Ok(i64::from_be_bytes(self.array()?)),
            marker => Err(Error::UbjsonUnknownMarker { marker }),
        }
    }

    fn array<const LENGTH: usize>(&mut self) -> Result<[u8; LENGTH], Error> {
        Ok(self
            .take(LENGTH)?
            .try_into()
            .expect("take returns the asked length"))
    }

    fn byte(&mut self) -> Result<u8, Error> {
        let byte = self.peek()?;
        self.position += 1;
        Ok(byte)
    }

    fn peek(&self) -> Result<u8, Error> {
        self.bytes
            .get(self.position)
            .copied()
            .ok_or(Error::UbjsonTruncated)
    }

    fn take(&mut self, count: usize) -> Result<&[u8], Error> {
        let end = self
            .position
            .checked_add(count)
            .filter(|end| *end <= self.bytes.len())
            .ok_or(Error::UbjsonTruncated)?;
        let taken = &self.bytes[self.position..end];
        self.position = end;
        Ok(taken)
    }
}

fn check_depth(depth: usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::UbjsonTooDeep);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query() -> Ubjson {
        Ubjson::object(vec![
            ("path", Ubjson::String("/a".to_owned())),
            ("from", Ubjson::Integer(1_795_939_200)),
            ("count", Ubjson::Integer(-1)),
            ("full", Ubjson::Bool(true)),
            ("msg", Ubjson::Bytes(vec![0x7B, 0x7D])),
            (
                "list",
                Ubjson::Array(vec![Ubjson::Integer(300), Ubjson::Null]),
            ),
        ])
    }

    const QUERY_BYTES: [u8; 66] = [
        b'{', b'U', 4, b'p', b'a', b't', b'h', b'S', b'U', 2, b'/', b'a', b'U', 4, b'f', b'r',
        b'o', b'm', b'l', 0x6B, 0x0B, 0xDB, 0x80, b'U', 5, b'c', b'o', b'u', b'n', b't', b'i',
        0xFF, b'U', 4, b'f', b'u', b'l', b'l', b'T', b'U', 3, b'm', b's', b'g', b'[', b'$', b'U',
        b'#', b'U', 2, 0x7B, 0x7D, b'U', 4, b'l', b'i', b's', b't', b'[', b'I', 0x01, 0x2C, b'Z',
        b']', b'}', 0x00,
    ];

    #[test]
    fn encodes_like_py_ubjson() {
        assert_eq!(encode_ubjson(&query()), QUERY_BYTES[..65].to_vec());
    }

    #[test]
    fn decodes_what_it_encodes() {
        assert_eq!(decode_ubjson(&QUERY_BYTES[..65]), Ok(query()));
    }

    #[test]
    fn encodes_64_bit_integers() {
        assert_eq!(
            encode_ubjson(&Ubjson::Integer(1 << 40)),
            vec![b'L', 0, 0, 1, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn encodes_a_float_as_f64() {
        assert_eq!(
            encode_ubjson(&Ubjson::Float(1.5)),
            vec![b'D', 0x3F, 0xF8, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn decodes_float32_char_and_no_op_values() {
        let bytes = [
            b'[', b'd', 0x3F, 0xC0, 0x00, 0x00, b'N', b'C', b'x', b'F', b'H', b'U', 1, b'7', b']',
        ];

        assert_eq!(
            decode_ubjson(&bytes),
            Ok(Ubjson::Array(vec![
                Ubjson::Float(1.5),
                Ubjson::String("x".to_owned()),
                Ubjson::Bool(false),
                Ubjson::String("7".to_owned())
            ]))
        );
    }

    #[test]
    fn decodes_counted_and_typed_containers() {
        let bytes = [
            b'[', b'#', b'U', 1, b'{', b'$', b'i', b'#', b'U', 1, b'U', 1, b'k', 0xFE,
        ];

        assert_eq!(
            decode_ubjson(&bytes),
            Ok(Ubjson::Array(vec![Ubjson::Object(vec![(
                "k".to_owned(),
                Ubjson::Integer(-2)
            )])]))
        );
    }

    #[test]
    fn decodes_a_typed_array_of_wider_integers() {
        assert_eq!(
            decode_ubjson(&[b'[', b'$', b'I', b'#', b'U', 2, 0x01, 0x00, 0xFF, 0xFF]),
            Ok(Ubjson::Array(vec![
                Ubjson::Integer(256),
                Ubjson::Integer(-1)
            ]))
        );
    }

    #[test]
    fn reads_members_and_numbers_through_the_accessors() {
        let value = query();

        assert_eq!(
            (
                value.get("path").and_then(Ubjson::as_str),
                value.get("from").and_then(Ubjson::as_i64),
                value.get("missing"),
                Ubjson::Null.get("path")
            ),
            (Some("/a"), Some(1_795_939_200), None, None)
        );
    }

    #[test]
    fn rejects_a_truncated_value() {
        assert_eq!(decode_ubjson(&[b'l', 0x00]), Err(Error::UbjsonTruncated));
    }

    #[test]
    fn rejects_an_unknown_marker() {
        assert_eq!(
            decode_ubjson(b"X"),
            Err(Error::UbjsonUnknownMarker { marker: b'X' })
        );
    }

    #[test]
    fn rejects_a_negative_length() {
        assert_eq!(
            decode_ubjson(&[b'S', b'i', 0xFF]),
            Err(Error::UbjsonNegativeLength { length: -1 })
        );
    }

    #[test]
    fn rejects_a_typed_container_without_a_count() {
        assert_eq!(decode_ubjson(b"[$U]"), Err(Error::UbjsonTypeWithoutCount));
    }

    #[test]
    fn rejects_bytes_after_the_value() {
        assert_eq!(
            decode_ubjson(&QUERY_BYTES),
            Err(Error::UbjsonTrailingBytes { count: 1 })
        );
    }

    #[test]
    fn rejects_nesting_deeper_than_64() {
        let bytes = [b'['; 65];

        assert_eq!(decode_ubjson(&bytes), Err(Error::UbjsonTooDeep));
    }

    #[test]
    fn rejects_a_string_that_is_not_utf8() {
        assert_eq!(
            decode_ubjson(&[b'S', b'U', 1, 0xFF]),
            Err(Error::TextNotUtf8)
        );
    }
}
