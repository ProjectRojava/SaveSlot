//! What a report says: `[step, [value, …], …]`, every value a text of JSON or null.

use std::fmt;

use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

use super::{VALUE_CHARS, Value, cut};

/// The step's number and the values of all groups.
pub(super) fn read(json: &str) -> Option<(usize, Vec<Value>)> {
    let parts: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
    let (number, groups) = parts.split_first()?;
    let number = usize::try_from(number.as_u64()?).ok()?;
    let mut values = Vec::new();
    for group in groups {
        for value in group.as_array()? {
            values.push(match value {
                serde_json::Value::Null => Value {
                    text: None,
                    cut: false,
                },
                serde_json::Value::String(s) => {
                    let (text, cut) = cut(s, VALUE_CHARS);
                    Value {
                        text: Some(text),
                        cut,
                    }
                }
                _ => return None,
            });
        }
    }
    Some((number, values))
}

impl Value {
    /// The value as people read it: a text without its quotes and escapes, anything else as
    /// written. `None` is NULL.
    pub fn shown(&self) -> Option<String> {
        let text = self.text.as_deref()?;
        if !text.starts_with('"') {
            return Some(text.to_owned());
        }
        if !self.cut {
            return Some(serde_json::from_str(text).unwrap_or_else(|_| text.to_owned()));
        }
        // The cut may have gone through an escape, at most `\ud83d\ude00` long.
        let mut end = text.len();
        for _ in 0..12 {
            let head = text.get(..end).unwrap_or_default();
            if let Ok(s) = serde_json::from_str::<String>(&format!("{head}\"")) {
                return Some(s);
            }
            end = head.char_indices().next_back().map_or(0, |(at, _)| at);
        }
        Some(text.to_owned())
    }
}

struct Fields;

impl<'de> Visitor<'de> for Fields {
    type Value = Vec<(String, String)>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        // The raw text, since a number read as one would lose digits.
        while let Some((name, value)) = map.next_entry::<String, Box<RawValue>>()? {
            out.push((name, value.get().to_owned()));
        }
        Ok(out)
    }
}

/// The fields of a record in their order, each value as the server wrote it. `None` when it is
/// no record, or was cut.
pub fn fields(value: &str) -> Option<Vec<(String, String)>> {
    let mut json = serde_json::Deserializer::from_str(value);
    let fields = json.deserialize_map(Fields).ok()?;
    json.end().ok()?;
    Some(fields)
}
