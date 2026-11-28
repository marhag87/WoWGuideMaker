//! Reading CBOR-encoded Lua values: what the client's `C_EncodingUtil.SerializeCBOR` and
//! QuestieDB write, and what the importer turns Lua literals into.
//!
//! A Lua table serializes either as a CBOR array (a proper sequence) or as a CBOR map (sparse or
//! keyed). These helpers accept both, so callers can treat values the way Lua code would.

use std::borrow::Cow;

use ciborium::Value;

pub fn int(value: &Value) -> Option<i64> {
    match value {
        Value::Integer(int) => i64::try_from(i128::from(*int)).ok(),
        // Lua numbers are doubles; whole floats count as integers.
        Value::Float(float) if float.fract() == 0.0 => Some(*float as i64),
        _ => None,
    }
}

pub fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Integer(int) => Some(i128::from(*int) as f64),
        Value::Float(float) => Some(*float),
        _ => None,
    }
}

/// Lua strings are bytes; the WoW encoder writes them as CBOR byte strings. Invalid UTF-8 is
/// replaced rather than rejected.
pub fn text(value: &Value) -> Option<Cow<'_, str>> {
    match value {
        Value::Text(text) => Some(Cow::Borrowed(text)),
        Value::Bytes(bytes) => Some(String::from_utf8_lossy(bytes)),
        _ => None,
    }
}

/// Whether a key is the string `name`.
pub fn is_key(value: &Value, name: &str) -> bool {
    text(value).is_some_and(|text| text == name)
}

/// Lua sequence semantics: element `i` (0-based here) is Lua index `i + 1`. Holes are `None`.
pub fn array(value: &Value) -> Vec<Option<&Value>> {
    match value {
        Value::Array(items) => items
            .iter()
            .map(|item| (!matches!(item, Value::Null)).then_some(item))
            .collect(),
        Value::Map(entries) => {
            let indexed: Vec<(usize, &Value)> = entries
                .iter()
                .filter_map(|(key, value)| {
                    let index = usize::try_from(int(key)?).ok()?;
                    (index >= 1).then_some((index, value))
                })
                .collect();
            let len = indexed.iter().map(|(index, _)| *index).max().unwrap_or(0);
            let mut items = vec![None; len];
            for (index, value) in indexed {
                items[index - 1] = Some(value);
            }
            items
        }
        _ => Vec::new(),
    }
}

/// Lua index `index` (1-based) of a table.
pub fn get(value: &Value, index: usize) -> Option<&Value> {
    match value {
        Value::Array(items) => items
            .get(index.checked_sub(1)?)
            .filter(|item| !matches!(item, Value::Null)),
        Value::Map(entries) => entries
            .iter()
            .find(|(key, _)| int(key) == i64::try_from(index).ok())
            .map(|(_, value)| value),
        _ => None,
    }
}

/// All key/value pairs. Arrays yield 1-based integer keys.
pub fn pairs(value: &Value) -> Vec<(Value, &Value)> {
    match value {
        Value::Array(items) => items
            .iter()
            .enumerate()
            .filter(|(_, item)| !matches!(item, Value::Null))
            .map(|(index, item)| (Value::Integer((index as u64 + 1).into()), item))
            .collect(),
        Value::Map(entries) => entries
            .iter()
            .map(|(key, value)| (key.clone(), value))
            .collect(),
        _ => Vec::new(),
    }
}

/// A list of integer ids (`{1, 2, 3}`), skipping anything else.
pub fn ids(value: &Value) -> Vec<u32> {
    array(value)
        .into_iter()
        .flatten()
        .filter_map(|item| u32::try_from(int(item)?).ok())
        .collect()
}

/// Compact Lua-like rendering, for inspecting data.
pub fn render(value: &Value) -> String {
    match value {
        Value::Integer(int) => i128::from(*int).to_string(),
        Value::Float(float) => float.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => "nil".to_owned(),
        Value::Text(_) | Value::Bytes(_) => format!("{:?}", text(value).unwrap_or_default()),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(render).collect();
            format!("{{{}}}", items.join(", "))
        }
        Value::Map(entries) => {
            let entries: Vec<String> = entries
                .iter()
                .map(|(key, value)| format!("[{}]={}", render(key), render(value)))
                .collect();
            format!("{{{}}}", entries.join(", "))
        }
        Value::Tag(tag, inner) => format!("tag{tag}({})", render(inner)),
        _ => format!("{value:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_lua_like() {
        let value = Value::Map(vec![(
            int_value(1),
            Value::Array(vec![Value::Bytes(b"Wolf".to_vec()), Value::Float(1.5)]),
        )]);
        assert_eq!(render(&value), r#"{[1]={"Wolf", 1.5}}"#);
    }

    fn int_value(n: i64) -> Value {
        Value::Integer(n.into())
    }

    #[test]
    fn map_with_holes_reads_as_array() {
        let value = Value::Map(vec![
            (int_value(1), int_value(10)),
            (int_value(3), int_value(30)),
        ]);
        assert_eq!(
            array(&value),
            vec![Some(&int_value(10)), None, Some(&int_value(30))]
        );
        assert_eq!(get(&value, 3), Some(&int_value(30)));
        assert_eq!(get(&value, 2), None);
    }

    #[test]
    fn whole_floats_are_integers() {
        assert_eq!(int(&Value::Float(42.0)), Some(42));
        assert_eq!(int(&Value::Float(4.5)), None);
    }

    #[test]
    fn ids_skip_non_numbers() {
        let value = Value::Array(vec![int_value(5), Value::Text("x".into()), int_value(7)]);
        assert_eq!(ids(&value), vec![5, 7]);
    }
}
