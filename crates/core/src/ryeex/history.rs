use super::{BlockKey, Channel, Cmd, Request};
use crate::protobuf::{encode_bytes_field, encode_varint_field};
use crate::ryeex_family::block_key_query;

const GROUP_FIELD: u32 = 1;
const GROUP_NAME_FIELD: u32 = 1;
const GROUP_STATUS_FIELD: u32 = 2;
const DATA_OBSOLETED: u64 = 1;
const TODAY: &str = "today";

/// RC4: lists the stored files; the first step of every health and sport pass.
pub fn fetch_brief() -> Request {
    Request::rc4(Cmd::DEV_RESULT_BRIEF)
}

/// RC4: one health file of the brief, answered with HealthResults.
pub fn fetch_health_file(key: &BlockKey) -> Request {
    keyed_fetch(Cmd::DEV_RESULT_HEALTH_DATA, key)
}

/// RC4: today's health so far, for a live refresh; it is never finalized.
pub fn fetch_today_health() -> Request {
    fetch_health_file(&BlockKey(TODAY.to_string()))
}

/// RC4: one sport file of the brief, answered with SportResults.
pub fn fetch_sport_file(key: &BlockKey) -> Request {
    keyed_fetch(Cmd::DEV_RESULT_SPORT_DATA, key)
}

/// RC4: marks the files read obsolete, so the watch deletes them; once per health pass and once per sport pass.
pub fn finalize_upload(keys: &[BlockKey]) -> Request {
    let mut body = Vec::new();
    for key in keys {
        let mut group = Vec::new();
        encode_bytes_field(GROUP_NAME_FIELD, key.0.as_bytes(), &mut group);
        encode_varint_field(GROUP_STATUS_FIELD, DATA_OBSOLETED, &mut group);
        encode_bytes_field(GROUP_FIELD, &group, &mut body);
    }
    Request {
        cmd: Cmd::APP_UPLOAD_DATA_FINALIZE,
        channel: Channel::Rc4,
        body,
    }
}

fn keyed_fetch(cmd: Cmd, key: &BlockKey) -> Request {
    Request {
        cmd,
        channel: Channel::Rc4,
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
    fn lists_the_brief_over_rc4_without_a_body() {
        assert_eq!(fetch_brief(), Request::rc4(Cmd::DEV_RESULT_BRIEF));
    }

    #[test]
    fn fetches_one_health_file_by_name() {
        assert_eq!(
            fetch_health_file(&key("h1")),
            Request {
                cmd: Cmd::DEV_RESULT_HEALTH_DATA,
                channel: Channel::Rc4,
                body: hex("0a026831"),
            }
        );
    }

    #[test]
    fn fetches_today_by_its_reserved_name() {
        assert_eq!(fetch_today_health().body, hex("0a05746f646179"));
    }

    #[test]
    fn fetches_one_sport_file_by_name() {
        assert_eq!(fetch_sport_file(&key("s1")).cmd, Cmd::DEV_RESULT_SPORT_DATA);
    }

    #[test]
    fn marks_every_file_read_obsolete() {
        assert_eq!(
            finalize_upload(&[key("h1"), key("s1")]),
            Request {
                cmd: Cmd::APP_UPLOAD_DATA_FINALIZE,
                channel: Channel::Rc4,
                body: hex("0a060a02683110010a060a0273311001"),
            }
        );
    }
}
