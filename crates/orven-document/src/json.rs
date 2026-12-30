use crate::{DocumentBody, DocumentError, ValueLimits, decode_binary_hex, raw_json};
use orven_core::{
    RecordReference,
    clock::Timestamp,
    identifier::RecordId,
    value::{Decimal, DocumentValue as V, FiniteFloat},
};
use serde_json::Value as J;
use std::collections::BTreeMap;

pub const TYPED_JSON_FORMAT: &str = "orvendb-typed-json-v1";
#[derive(Clone, Copy, Debug)]
pub struct JsonLimits {
    pub maximum_file_bytes: usize,
    pub maximum_record_bytes: usize,
    pub maximum_records: usize,
    pub maximum_json_nodes: usize,
    pub maximum_working_bytes: usize,
}
impl Default for JsonLimits {
    fn default() -> Self {
        Self {
            maximum_file_bytes: 16_777_216,
            maximum_record_bytes: 8_388_608,
            maximum_records: 256,
            maximum_json_nodes: 131072,
            maximum_working_bytes: 67_108_864,
        }
    }
}
impl JsonLimits {
    pub fn validate(self) -> Result<(), DocumentError> {
        if self.maximum_file_bytes == 0
            || self.maximum_file_bytes > 67_108_864
            || self.maximum_record_bytes == 0
            || self.maximum_record_bytes > self.maximum_file_bytes
            || self.maximum_records == 0
            || self.maximum_records > 256
            || self.maximum_json_nodes == 0
            || self.maximum_json_nodes > 1_048_576
            || self.maximum_working_bytes == 0
            || self.maximum_working_bytes > 67_108_864
        {
            return Err(DocumentError::Limit);
        }
        Ok(())
    }
}
pub struct ImportedDocument {
    pub id: Option<RecordId>,
    pub body: DocumentBody,
}
pub fn parse_json_documents(
    bytes: &[u8],
    limits: ValueLimits,
    json: JsonLimits,
) -> Result<Vec<ImportedDocument>, DocumentError> {
    limits.validate()?;
    let J::Array(records) = raw_json::parse(bytes, json)? else {
        return Err(DocumentError::TypeMismatch);
    };
    if records.is_empty() || records.len() > json.maximum_records {
        return Err(DocumentError::Limit);
    }
    let mut output = Vec::new();
    output.try_reserve_exact(records.len())?;
    let mut used = 0usize;
    for record in records {
        let document = import_record(record, limits, json)?;
        used = used
            .saturating_add(document.body.footprint().estimated_memory_bytes)
            .saturating_add(1024);
        if used > json.maximum_working_bytes {
            return Err(DocumentError::Limit);
        }
        output.push(document);
    }
    Ok(output)
}
pub fn parse_json_document(
    bytes: &[u8],
    limits: ValueLimits,
    json: JsonLimits,
) -> Result<ImportedDocument, DocumentError> {
    if bytes.len() > json.maximum_record_bytes {
        return Err(DocumentError::Limit);
    }
    import_record(raw_json::parse(bytes, json)?, limits, json)
}
fn import_record(
    record: J,
    limits: ValueLimits,
    json: JsonLimits,
) -> Result<ImportedDocument, DocumentError> {
    limits.validate()?;
    if json_size(&record)? > json.maximum_record_bytes {
        return Err(DocumentError::Limit);
    }
    let mut object = object(record)?;
    let id = match object.remove("id") {
        None | Some(J::Null) => None,
        Some(J::String(id)) => Some(id.parse().map_err(|_| DocumentError::InvalidId)?),
        _ => return Err(DocumentError::TypeMismatch),
    };
    let value = object.remove("body").ok_or(DocumentError::Missing)?;
    if !object.is_empty() {
        return Err(DocumentError::TypeMismatch);
    }
    let body = DocumentBody::new(typed_value(value, limits, 1)?, limits)?;
    Ok(ImportedDocument { id, body })
}
fn json_size(value: &J) -> Result<usize, DocumentError> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).map_err(|_| DocumentError::Encoding)?;
    Ok(count.0)
}
fn object(value: J) -> Result<serde_json::Map<String, J>, DocumentError> {
    if let J::Object(value) = value {
        Ok(value)
    } else {
        Err(DocumentError::TypeMismatch)
    }
}
fn text(value: J) -> Result<String, DocumentError> {
    if let J::String(value) = value {
        Ok(value)
    } else {
        Err(DocumentError::TypeMismatch)
    }
}
fn typed_value(value: J, limits: ValueLimits, depth: usize) -> Result<V, DocumentError> {
    if depth > limits.maximum_depth {
        return Err(DocumentError::Limit);
    }
    let mut object = object(value)?;
    let kind = text(object.remove("type").ok_or(DocumentError::Missing)?)?;
    let value = object.remove("value").ok_or(DocumentError::Missing)?;
    if !object.is_empty() {
        return Err(DocumentError::TypeMismatch);
    }
    let invalid = |_| DocumentError::TypeMismatch;
    Ok(match kind.as_str() {
        "null" if value.is_null() => V::Null,
        "boolean" => V::Boolean(value.as_bool().ok_or(DocumentError::TypeMismatch)?),
        "integer" => V::Integer(text(value)?.parse().map_err(invalid)?),
        "unsigned" => V::Unsigned(text(value)?.parse().map_err(invalid)?),
        "float" => V::Float(FiniteFloat::new(
            text(value)?
                .parse::<f64>()
                .map_err(|_| DocumentError::TypeMismatch)?,
        )?),
        "decimal" => {
            let mut decimal = self::object(value)?;
            let coefficient = text(
                decimal
                    .remove("coefficient")
                    .ok_or(DocumentError::Missing)?,
            )?
            .parse::<i128>()
            .map_err(|_| DocumentError::TypeMismatch)?;
            let scale = decimal
                .remove("scale")
                .and_then(|value| value.as_u64())
                .ok_or(DocumentError::TypeMismatch)?;
            if !decimal.is_empty() {
                return Err(DocumentError::TypeMismatch);
            }
            V::Decimal(Decimal::new(
                coefficient,
                u8::try_from(scale).map_err(|_| DocumentError::TypeMismatch)?,
            )?)
        }
        "string" => {
            let value = text(value)?;
            if value.len() > limits.maximum_string_bytes {
                return Err(DocumentError::Limit);
            }
            V::String(value)
        }
        "timestamp" => V::Timestamp(Timestamp::from_unix_micros(
            text(value)?.parse().map_err(invalid)?,
        )),
        "uuid" => V::Uuid(
            text(value)?
                .parse()
                .map_err(|_| DocumentError::TypeMismatch)?,
        ),
        "binary" => V::Binary(decode_binary_hex(&text(value)?, limits)?),
        "reference" => {
            let mut reference = self::object(value)?;
            let store = text(reference.remove("store").ok_or(DocumentError::Missing)?)?;
            let namespace = text(
                reference
                    .remove("namespace")
                    .ok_or(DocumentError::Missing)?,
            )?;
            let database = text(reference.remove("database").ok_or(DocumentError::Missing)?)?;
            let collection = text(
                reference
                    .remove("collection")
                    .ok_or(DocumentError::Missing)?,
            )?;
            let record = text(reference.remove("record").ok_or(DocumentError::Missing)?)?;
            if !reference.is_empty() {
                return Err(DocumentError::TypeMismatch);
            }
            V::Reference(Box::new(RecordReference::parse_parts(
                &store,
                &namespace,
                &database,
                &collection,
                &record,
            )?))
        }
        "object" => {
            let mut fields = BTreeMap::new();
            let values = self::object(value)?;
            if values.len() > limits.maximum_fields {
                return Err(DocumentError::Limit);
            }
            for (name, value) in values {
                crate::check_field_name(&name)?;
                fields.insert(name, typed_value(value, limits, depth + 1)?);
            }
            V::Object(fields)
        }
        "array" => {
            let J::Array(values) = value else {
                return Err(DocumentError::TypeMismatch);
            };
            if values.len() > limits.maximum_array_entries {
                return Err(DocumentError::Limit);
            }
            let mut array = Vec::new();
            array.try_reserve_exact(values.len())?;
            for value in values {
                array.push(typed_value(value, limits, depth + 1)?);
            }
            V::Array(array)
        }
        _ => return Err(DocumentError::Unsupported),
    })
}
