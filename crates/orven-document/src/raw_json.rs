use crate::{DocumentError, JsonLimits};
use serde::de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::fmt;

struct Budget {
    exhausted: bool,
    nodes: usize,
    bytes: usize,
    limits: JsonLimits,
}
impl Budget {
    fn charge<E: Error>(&mut self, bytes: usize) -> Result<(), E> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > self.limits.maximum_working_bytes {
            self.exhausted = true;
            return Err(E::custom("JSON budget"));
        }
        Ok(())
    }
    fn text<E: Error>(&mut self, text: &str) -> Result<(), E> {
        if text.len() > self.limits.maximum_record_bytes {
            self.exhausted = true;
            return Err(E::custom("JSON string limit"));
        }
        self.charge(text.len().saturating_mul(2))
    }
}
struct Seed<'a> {
    budget: &'a mut Budget,
    depth: usize,
}
impl<'de> DeserializeSeed<'de> for Seed<'_> {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        self.budget.nodes = self.budget.nodes.saturating_add(1);
        if self.budget.nodes > self.budget.limits.maximum_json_nodes || self.depth > 160 {
            self.budget.exhausted = true;
            return Err(D::Error::custom("JSON structure limit"));
        }
        self.budget.charge::<D::Error>(256)?;
        deserializer.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Seed<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded JSON value")
    }
    fn visit_unit<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }
    fn visit_i64<E: Error>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }
    fn visit_u64<E: Error>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }
    fn visit_f64<E: Error>(self, value: f64) -> Result<Value, E> {
        Ok(Value::Number(
            Number::from_f64(value).ok_or_else(|| E::custom("JSON number"))?,
        ))
    }
    fn visit_str<E: Error>(self, value: &str) -> Result<Value, E> {
        self.budget.text::<E>(value)?;
        Ok(Value::String(value.to_owned()))
    }
    fn visit_string<E: Error>(self, value: String) -> Result<Value, E> {
        self.budget.text::<E>(&value)?;
        Ok(Value::String(value))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element_seed(Seed {
            budget: self.budget,
            depth: self.depth + 1,
        })? {
            if values.len() >= 65536 {
                return Err(A::Error::custom("JSON array limit"));
            }
            values
                .try_reserve(1)
                .map_err(|_| A::Error::custom("JSON allocation"))?;
            values.push(value);
        }
        Ok(Value::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
        let mut fields = Map::new();
        while let Some(key) = object.next_key::<String>()? {
            if fields.len() >= 4096 || key.len() > 256 || fields.contains_key(&key) {
                return Err(A::Error::custom("JSON object key"));
            }
            self.budget.charge::<A::Error>(256)?;
            self.budget.text::<A::Error>(&key)?;
            let value = object.next_value_seed(Seed {
                budget: self.budget,
                depth: self.depth + 1,
            })?;
            fields.insert(key, value);
        }
        Ok(Value::Object(fields))
    }
}
pub(crate) fn parse(bytes: &[u8], limits: JsonLimits) -> Result<Value, DocumentError> {
    limits.validate()?;
    if bytes.len() > limits.maximum_file_bytes {
        return Err(DocumentError::Limit);
    }
    let mut budget = Budget {
        exhausted: false,
        nodes: 0,
        bytes: bytes.len().saturating_mul(2),
        limits,
    };
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    decoder.disable_recursion_limit();
    let value = Seed {
        budget: &mut budget,
        depth: 0,
    }
    .deserialize(&mut decoder)
    .map_err(|error| {
        if budget.exhausted {
            DocumentError::Limit
        } else {
            location(error)
        }
    })?;
    decoder.end().map_err(location)?;
    Ok(value)
}
fn location(error: serde_json::Error) -> DocumentError {
    DocumentError::Json {
        line: error.line(),
        column: error.column(),
    }
}
