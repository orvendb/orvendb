use crate::{DocumentBody, DocumentError, ValueLimits, binary_hex, measure_value};
use orven_core::{RecordReference, identifier::RecordId, value::DocumentValue as V};
use serde::{
    Serialize, Serializer,
    ser::{SerializeMap, SerializeSeq},
};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

struct Typed<'a>(&'a V, ValueLimits);
struct Fields<'a>(&'a BTreeMap<String, V>, ValueLimits);
struct Values<'a>(&'a [V], ValueLimits);
struct Reference<'a>(&'a RecordReference);
impl Serialize for Fields<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, value) in self.0 {
            map.serialize_entry(name, &Typed(value, self.1))?;
        }
        map.end()
    }
}
impl Serialize for Values<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for value in self.0 {
            sequence.serialize_element(&Typed(value, self.1))?;
        }
        sequence.end()
    }
}
impl Serialize for Reference<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(5))?;
        map.serialize_entry("store", self.0.store().as_str())?;
        map.serialize_entry("namespace", self.0.database().namespace.as_str())?;
        map.serialize_entry("database", self.0.database().database.as_str())?;
        map.serialize_entry("collection", self.0.collection().as_str())?;
        map.serialize_entry("record", self.0.record().as_str())?;
        map.end()
    }
}
impl Serialize for Typed<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("type", self.0.kind())?;
        match self.0 {
            V::Null => map.serialize_entry("value", &())?,
            V::Boolean(value) => map.serialize_entry("value", value)?,
            V::Integer(value) => map.serialize_entry("value", &value.to_string())?,
            V::Unsigned(value) => map.serialize_entry("value", &value.to_string())?,
            V::Float(value) => map.serialize_entry("value", &value.get().to_string())?,
            V::Decimal(value) => {
                #[derive(Serialize)]
                struct Decimal {
                    coefficient: String,
                    scale: u8,
                }
                map.serialize_entry(
                    "value",
                    &Decimal {
                        coefficient: value.coefficient().to_string(),
                        scale: value.scale(),
                    },
                )?;
            }
            V::String(value) => map.serialize_entry("value", value)?,
            V::Binary(value) => map.serialize_entry(
                "value",
                &binary_hex(value, self.1).map_err(serde::ser::Error::custom)?,
            )?,
            V::Timestamp(value) => {
                map.serialize_entry("value", &value.unix_micros().to_string())?
            }
            V::Uuid(value) => map.serialize_entry("value", &value.to_string())?,
            V::Reference(value) => map.serialize_entry("value", &Reference(value))?,
            V::Object(value) => map.serialize_entry("value", &Fields(value, self.1))?,
            V::Array(value) => map.serialize_entry("value", &Values(value, self.1))?,
        }
        map.end()
    }
}
struct Record<'a> {
    id: Option<&'a RecordId>,
    body: &'a DocumentBody,
    limits: ValueLimits,
}
impl Serialize for Record<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("id", &self.id.map(RecordId::as_str))?;
        map.serialize_entry("body", &Typed(self.body.value(), self.limits))?;
        map.end()
    }
}
struct Bounded<'a, W: Write> {
    writer: &'a mut W,
    written: usize,
    maximum: usize,
    exhausted: bool,
}
impl<W: Write> Write for Bounded<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum.saturating_sub(self.written) {
            self.exhausted = true;
            return Err(io::Error::other("JSON output limit"));
        }
        let written = self.writer.write(bytes)?;
        self.written = self.written.saturating_add(written);
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}
pub fn write_json_document<W: Write>(
    writer: &mut W,
    id: Option<&RecordId>,
    body: &DocumentBody,
    limits: ValueLimits,
    maximum_bytes: usize,
) -> Result<usize, DocumentError> {
    let size = measure_value(body.value(), limits)?;
    if maximum_bytes == 0
        || maximum_bytes > 67_108_864
        || size
            .estimated_memory_bytes
            .saturating_add(size.encoded_bytes.saturating_mul(2))
            > limits.maximum_working_bytes
    {
        return Err(DocumentError::Limit);
    }
    let mut output = Bounded {
        writer,
        written: 0,
        maximum: maximum_bytes,
        exhausted: false,
    };
    serde_json::to_writer(&mut output, &Record { id, body, limits }).map_err(|error| {
        if output.exhausted {
            DocumentError::Limit
        } else if error.is_io() {
            DocumentError::InterchangeIo
        } else {
            DocumentError::Encoding
        }
    })?;
    Ok(output.written)
}
