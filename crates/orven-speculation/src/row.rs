use std::{collections::BTreeMap, fmt};

use orven_core::value::{DocumentValue, FieldValue};

use crate::ReferenceError;

pub const MAX_ROW_BYTES: usize = 1_048_576;
pub const MAX_ROW_FIELDS: usize = 64;

#[derive(Clone, PartialEq)]
pub struct ScanRow {
    pub(crate) key: Vec<u8>,
    pub(crate) fields: BTreeMap<String, DocumentValue>,
}
impl ScanRow {
    pub fn new(
        key: &[u8],
        fields: BTreeMap<String, DocumentValue>,
    ) -> Result<Self, ReferenceError> {
        let row = Self {
            key: Vec::new(),
            fields,
        };
        Self::decode(key, &row.encode()?)
    }
    pub fn key(&self) -> &[u8] {
        &self.key
    }
    pub fn field(&self, name: &str) -> FieldValue<'_> {
        self.fields
            .get(name)
            .map_or(FieldValue::Missing, FieldValue::Present)
    }
    pub fn fields(&self) -> &BTreeMap<String, DocumentValue> {
        &self.fields
    }
    pub fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.key.capacity()
            + self
                .fields
                .iter()
                .map(|(name, value)| {
                    name.capacity()
                        + size_of::<String>()
                        + size_of::<DocumentValue>()
                        + 64
                        + match value {
                            DocumentValue::String(text) => text.capacity(),
                            DocumentValue::Binary(bytes) => bytes.capacity(),
                            _ => 0,
                        }
                })
                .sum::<usize>()
    }
}
impl fmt::Debug for ScanRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScanRow")
            .field("key_bytes", &self.key.len())
            .field("fields", &self.fields.len())
            .finish_non_exhaustive()
    }
}
pub(crate) fn check_field(name: &str) -> Result<(), ReferenceError> {
    if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        Err(ReferenceError::Encoding)
    } else {
        Ok(())
    }
}
