use super::{Cmd, Error, Request};
use crate::protobuf::{decode_fields, encode_bytes_field, find_all_bytes};

const BRIEF_HEALTH_FIELD: u32 = 1;
const BRIEF_SPORT_FIELD: u32 = 2;
const QUERY_KEY_FIELD: u32 = 1;
const DELETE_KEYS_FIELD: u32 = 1;
const MAX_DELETE_KEYS: usize = 16;

/// Opaque name of one block the watch stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockKey(pub String);

/// The stored blocks, in the order to fetch them: up to 7 health and 30 sport keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    pub health: Vec<BlockKey>,
    pub sport: Vec<BlockKey>,
}

/// AES: lists the stored blocks; the watch decides which exist, today included.
pub fn fetch_fitness_brief() -> Request {
    Request::without_body(Cmd::FETCH_FITNESS_BRIEF)
}

pub fn decode_brief(value: &[u8]) -> Result<Brief, Error> {
    let fields = decode_fields(value)?;
    Ok(Brief {
        health: block_keys(&find_all_bytes(&fields, BRIEF_HEALTH_FIELD)),
        sport: block_keys(&find_all_bytes(&fields, BRIEF_SPORT_FIELD)),
    })
}

/// AES: one health block, answered with a HealthResult.
pub fn fetch_health_data(key: &BlockKey) -> Request {
    keyed_query(Cmd::FETCH_HEALTH_DATA, key)
}

/// AES: one sport block, answered with a SportResult.
pub fn fetch_sport_data(key: &BlockKey) -> Request {
    keyed_query(Cmd::FETCH_SPORT_DATA, key)
}

/// AES, at the end of each pass, with the keys read; the watch takes at most 16.
pub fn delete_fitness_data(keys: &[BlockKey]) -> Result<Request, Error> {
    if keys.len() > MAX_DELETE_KEYS {
        return Err(Error::TooManyKeys { count: keys.len() });
    }
    let mut body = Vec::new();
    for key in keys {
        encode_bytes_field(DELETE_KEYS_FIELD, key.0.as_bytes(), &mut body);
    }
    Ok(Request {
        cmd: Cmd::DELETE_FITNESS_DATA,
        body,
    })
}

fn keyed_query(cmd: Cmd, key: &BlockKey) -> Request {
    let mut body = Vec::new();
    encode_bytes_field(QUERY_KEY_FIELD, key.0.as_bytes(), &mut body);
    Request { cmd, body }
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
    fn fetches_one_health_block_by_key() {
        assert_eq!(
            fetch_health_data(&key("h1")),
            Request {
                cmd: Cmd::FETCH_HEALTH_DATA,
                body: hex("0a026831"),
            }
        );
    }

    #[test]
    fn fetches_one_sport_block_by_key() {
        assert_eq!(fetch_sport_data(&key("h1")).cmd, Cmd::FETCH_SPORT_DATA);
    }

    #[test]
    fn lists_the_brief_without_a_body() {
        assert_eq!(fetch_fitness_brief().cmd, Cmd::FETCH_FITNESS_BRIEF);
    }

    #[test]
    fn deletes_every_key_read() {
        assert_eq!(
            delete_fitness_data(&[key("h1"), key("h2")]),
            Ok(Request {
                cmd: Cmd::DELETE_FITNESS_DATA,
                body: hex("0a0268310a026832"),
            })
        );
    }

    #[test]
    fn refuses_to_delete_more_than_16_keys() {
        let keys = vec![key("h"); 17];

        assert_eq!(
            delete_fitness_data(&keys),
            Err(Error::TooManyKeys { count: 17 })
        );
    }
}
