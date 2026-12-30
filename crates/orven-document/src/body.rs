use crate::{
    DocumentError, ValueFootprint, ValueLimits, decode_value, encode_value, measure_value,
};
use orven_core::value::{DocumentValue, FieldValue, FiniteFloat};

#[derive(Clone, PartialEq)]
pub struct DocumentBody {
    value: DocumentValue,
    footprint: ValueFootprint,
}
impl DocumentBody {
    pub fn new(mut value: DocumentValue, limits: ValueLimits) -> Result<Self, DocumentError> {
        let footprint = measure_value(&value, limits)?;
        if !matches!(value, DocumentValue::Object(_)) {
            return Err(DocumentError::TypeMismatch);
        }
        canonicalize(&mut value)?;
        Ok(Self { value, footprint })
    }
    pub fn decode(bytes: &[u8], limits: ValueLimits) -> Result<Self, DocumentError> {
        Self::new(decode_value(bytes, limits)?, limits)
    }
    pub fn encode(&self, limits: ValueLimits) -> Result<Vec<u8>, DocumentError> {
        encode_value(&self.value, limits)
    }
    pub fn value(&self) -> &DocumentValue {
        &self.value
    }
    pub fn into_value(self) -> DocumentValue {
        self.value
    }
    pub fn field(&self, name: &str) -> FieldValue<'_> {
        self.value.field(name)
    }
    pub fn footprint(&self) -> ValueFootprint {
        self.footprint
    }
}
impl std::fmt::Debug for DocumentBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentBody")
            .field("encoded_bytes", &self.footprint.encoded_bytes)
            .field("nodes", &self.footprint.nodes)
            .finish_non_exhaustive()
    }
}
fn canonicalize(value: &mut DocumentValue) -> Result<(), DocumentError> {
    match value {
        DocumentValue::Float(value) if value.get() == 0.0 => *value = FiniteFloat::new(0.0)?,
        DocumentValue::Object(fields) => {
            for value in fields.values_mut() {
                canonicalize(value)?;
            }
        }
        DocumentValue::Array(values) => {
            for value in values {
                canonicalize(value)?;
            }
        }
        _ => (),
    };
    Ok(())
}
