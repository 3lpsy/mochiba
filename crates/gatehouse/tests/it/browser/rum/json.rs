use super::super::model::Result;
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value};
use std::fmt;

struct Checked(Value);
impl<'de> Deserialize<'de> for Checked {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_any(Unique)
    }
}
struct Unique;
impl<'de> Visitor<'de> for Unique {
    type Value = Checked;
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON without duplicate object keys")
    }
    fn visit_bool<E: de::Error>(self, value: bool) -> std::result::Result<Checked, E> {
        Ok(Checked(Value::Bool(value)))
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> std::result::Result<Checked, E> {
        Ok(Checked(value.into()))
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<Checked, E> {
        Ok(Checked(value.into()))
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> std::result::Result<Checked, E> {
        serde_json::Number::from_f64(value)
            .map(|value| Checked(value.into()))
            .ok_or_else(|| E::custom("finite JSON number required"))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> std::result::Result<Checked, E> {
        Ok(Checked(value.into()))
    }
    fn visit_string<E: de::Error>(self, value: String) -> std::result::Result<Checked, E> {
        Ok(Checked(value.into()))
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Checked, E> {
        Ok(Checked(Value::Null))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut values: A) -> std::result::Result<Checked, A::Error> {
        let mut result = Vec::new();
        while let Some(Checked(value)) = values.next_element()? {
            result.push(value);
        }
        Ok(Checked(Value::Array(result)))
    }
    fn visit_map<A: MapAccess<'de>>(
        self,
        mut entries: A,
    ) -> std::result::Result<Checked, A::Error> {
        let mut result = Map::new();
        while let Some((key, Checked(value))) = entries.next_entry::<String, Checked>()? {
            if result.insert(key, value).is_some() {
                return Err(de::Error::custom("duplicate JSON key"));
            }
        }
        Ok(Checked(Value::Object(result)))
    }
}
pub fn decode(raw: &[u8]) -> Result<Value> {
    if raw.is_empty() || raw.len() > 1024 * 1024 {
        return Err("bounded JSON event required".into());
    }
    Ok(serde_json::from_slice::<Checked>(raw)?.0)
}
