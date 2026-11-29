use super::{BlockKey, Cmd, Error, Request};
use crate::protobuf::encode_bytes_field;
use crate::ryeex_family::block_key_query;

const DELETE_KEYS_FIELD: u32 = 1;
const MAX_DELETE_KEYS: usize = 16;

/// AES: lists the stored blocks; the watch decides which exist, today included.
pub fn fetch_fitness_brief() -> Request {
    Request::without_body(Cmd::FETCH_FITNESS_BRIEF)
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
    Request {
        cmd,
        body: block_key_query(key),
    }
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
