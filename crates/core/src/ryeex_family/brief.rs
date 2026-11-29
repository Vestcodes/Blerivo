use super::Error;
use crate::protobuf::{decode_fields, encode_bytes_field, find_all_bytes};

const BRIEF_HEALTH_FIELD: u32 = 1;
const BRIEF_SPORT_FIELD: u32 = 2;
const QUERY_KEY_FIELD: u32 = 1;

/// Opaque name of one block the watch stores; Ryeex calls it a file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockKey(pub String);

/// The stored blocks, in the order to fetch them: up to 7 health and 30 sport keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    pub health: Vec<BlockKey>,
    pub sport: Vec<BlockKey>,
}

pub fn decode_brief(value: &[u8]) -> Result<Brief, Error> {
    let fields = decode_fields(value)?;
    Ok(Brief {
        health: block_keys(&find_all_bytes(&fields, BRIEF_HEALTH_FIELD)),
        sport: block_keys(&find_all_bytes(&fields, BRIEF_SPORT_FIELD)),
    })
}

/// The body of a health or sport query: the key as field 1.
pub(crate) fn block_key_query(key: &BlockKey) -> Vec<u8> {
    let mut body = Vec::new();
    encode_bytes_field(QUERY_KEY_FIELD, key.0.as_bytes(), &mut body);
    body
}

fn block_keys(entries: &[&[u8]]) -> Vec<BlockKey> {
    entries
        .iter()
        .map(|entry| BlockKey(String::from_utf8_lossy(entry).into_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn key(name: &str) -> BlockKey {
        BlockKey(name.to_string())
    }

    #[test]
    fn decodes_the_health_and_sport_keys_in_order() {
        assert_eq!(
            decode_brief(&hex("0a0268310a02683212027331")),
            Ok(Brief {
                health: vec![key("h1"), key("h2")],
                sport: vec![key("s1")],
            })
        );
    }

    #[test]
    fn queries_a_block_by_its_key() {
        assert_eq!(block_key_query(&key("h1")), hex("0a026831"));
    }
}
