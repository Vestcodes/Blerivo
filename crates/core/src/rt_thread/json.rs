use serde_json::Value;

use super::Error;

/// Writes JSON with Python `json.dumps` separators (`", "` and `": "`), as the vendor app sends it.
pub(super) fn python_json(value: &Value) -> Vec<u8> {
    let mut out = String::new();
    write_value(value, &mut out);
    out.into_bytes()
}

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    out.push_str(", ");
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Object(members) => {
            out.push('{');
            for (position, (key, member)) in members.iter().enumerate() {
                if position > 0 {
                    out.push_str(", ");
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push_str(": ");
                write_value(member, out);
            }
            out.push('}');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

pub(super) fn parse_json(bytes: &[u8]) -> Result<Value, Error> {
    serde_json::from_slice(bytes).map_err(|_| Error::InvalidJson)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn writes_python_separators() {
        assert_eq!(
            python_json(&json!({"keys": ["a", "b\""], "n": 1})),
            br#"{"keys": ["a", "b\""], "n": 1}"#.to_vec()
        );
    }

    #[test]
    fn rejects_text_that_is_not_json() {
        assert_eq!(parse_json(b"{"), Err(Error::InvalidJson));
    }
}
