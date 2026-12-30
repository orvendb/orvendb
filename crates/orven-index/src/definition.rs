use crate::{IndexError, component};
use orven_catalog::{RootKey, RootKind};
use orven_core::{CollectionId, RecordId, Revision, value::DocumentValue};
use orven_document::StoredDocument;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Ascending,
    Descending,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexType {
    Boolean,
    Integer,
    Unsigned,
    Float,
    Decimal,
    String,
    Binary,
    Timestamp,
    Uuid,
    Reference,
}
impl IndexType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Unsigned => "unsigned",
            Self::Float => "float",
            Self::Decimal => "decimal",
            Self::String => "string",
            Self::Binary => "binary",
            Self::Timestamp => "timestamp",
            Self::Uuid => "uuid",
            Self::Reference => "reference",
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexField {
    pub path: Vec<String>,
    pub kind: IndexType,
    pub direction: Direction,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexDefinition {
    format: u32,
    collection: String,
    name: String,
    generation: String,
    fields: Vec<IndexField>,
    unique: bool,
    sparse: bool,
}
pub struct PrimaryIndex {
    collection: CollectionId,
}
impl PrimaryIndex {
    pub fn new(collection: CollectionId) -> Self {
        Self { collection }
    }
    pub fn root_key(&self) -> Result<RootKey, IndexError> {
        Ok(RootKey::new(
            RootKind::Collection,
            self.collection.as_str(),
        )?)
    }
    pub fn key(id: &RecordId) -> &[u8] {
        id.as_str().as_bytes()
    }
    pub fn visible(document: &StoredDocument) -> bool {
        !document.is_deleted()
    }
}
pub fn metadata_root() -> Result<RootKey, IndexError> {
    Ok(RootKey::new(RootKind::Internal, "orven_indexes_v1")?)
}
pub fn metadata_prefix(collection: &CollectionId) -> Vec<u8> {
    format!("{}/", collection.as_str()).into_bytes()
}
pub fn metadata_key(collection: &CollectionId, name: &str) -> Result<Vec<u8>, IndexError> {
    check_name(name)?;
    let mut key = metadata_prefix(collection);
    key.extend_from_slice(name.as_bytes());
    Ok(key)
}
fn check_name(name: &str) -> Result<(), IndexError> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(IndexError::Definition);
    }
    Ok(())
}
impl IndexDefinition {
    pub fn new(
        collection: &CollectionId,
        name: &str,
        generation: Revision,
        fields: Vec<IndexField>,
        unique: bool,
        sparse: bool,
    ) -> Result<Self, IndexError> {
        let definition = Self {
            format: 1,
            collection: collection.as_str().into(),
            name: name.into(),
            generation: generation.to_string(),
            fields,
            unique,
            sparse,
        };
        definition.validate()?;
        Ok(definition)
    }
    fn validate(&self) -> Result<(), IndexError> {
        if self.format != 1 || self.fields.is_empty() || self.fields.len() > 8 {
            return Err(IndexError::Definition);
        }
        check_name(&self.name)?;
        self.collection()?;
        self.generation()?;
        let mut bytes = 0usize;
        for (position, field) in self.fields.iter().enumerate() {
            if field.path.is_empty()
                || field.path.len() > 16
                || self
                    .fields
                    .iter()
                    .take(position)
                    .any(|other| other.path == field.path)
            {
                return Err(IndexError::Definition);
            }
            for name in &field.path {
                if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
                    return Err(IndexError::Definition);
                }
                bytes = bytes.saturating_add(name.len());
            }
        }
        if bytes > 1024 {
            return Err(IndexError::Limit);
        }
        Ok(())
    }
    pub fn collection(&self) -> Result<CollectionId, IndexError> {
        self.collection.parse().map_err(|_| IndexError::Encoding)
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn generation(&self) -> Result<Revision, IndexError> {
        self.generation.parse().map_err(|_| IndexError::Encoding)
    }
    pub fn fields(&self) -> &[IndexField] {
        &self.fields
    }
    pub fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.collection.capacity()
            + self.name.capacity()
            + self.generation.capacity()
            + self.fields.capacity() * size_of::<IndexField>()
            + self
                .fields
                .iter()
                .map(|field| {
                    field.path.capacity() * size_of::<String>()
                        + field.path.iter().map(String::capacity).sum::<usize>()
                })
                .sum::<usize>()
    }
    pub fn unique(&self) -> bool {
        self.unique
    }
    pub fn sparse(&self) -> bool {
        self.sparse
    }
    pub fn root_key(&self) -> Result<RootKey, IndexError> {
        let suffix = u128::from_be_bytes(self.generation()?.to_bytes());
        Ok(RootKey::new(RootKind::Index, &format!("ix_{suffix:032x}"))?)
    }
    pub fn metadata_key(&self) -> Result<Vec<u8>, IndexError> {
        metadata_key(&self.collection()?, &self.name)
    }
    pub fn encode(&self) -> Result<Vec<u8>, IndexError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|_| IndexError::Encoding)?;
        if bytes.len() > 8192 {
            return Err(IndexError::Limit);
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, IndexError> {
        if bytes.len() > 8192 {
            return Err(IndexError::Limit);
        }
        let value: Self = serde_json::from_slice(bytes).map_err(|_| IndexError::Encoding)?;
        value.validate().map_err(|_| IndexError::Encoding)?;
        Ok(value)
    }
    pub fn prefix(&self, values: &[Option<&DocumentValue>]) -> Result<Vec<u8>, IndexError> {
        if values.len() > self.fields.len() {
            return Err(IndexError::Definition);
        }
        let mut key = Vec::new();
        for (field, value) in self.fields.iter().zip(values) {
            key.extend(component(field, *value)?);
            if key.len() > 768 {
                return Err(IndexError::Limit);
            }
        }
        Ok(key)
    }
    pub fn values_key(&self, document: &StoredDocument) -> Result<Option<Vec<u8>>, IndexError> {
        let Some(body) = document.body() else {
            return Ok(None);
        };
        let mut values = Vec::new();
        values.try_reserve_exact(self.fields.len())?;
        let mut absent = false;
        for field in &self.fields {
            let mut value = Some(body.value());
            for name in &field.path {
                value = match value {
                    None | Some(DocumentValue::Null) => None,
                    Some(DocumentValue::Object(fields)) => fields.get(name),
                    _ => return Err(IndexError::Type),
                };
            }
            absent |= value.is_none();
            values.push(value);
        }
        let key = self.prefix(&values)?;
        Ok(if self.sparse && absent {
            None
        } else {
            Some(key)
        })
    }
    pub fn entry_key(&self, values: &[u8], id: &RecordId) -> Result<Vec<u8>, IndexError> {
        if self.unique {
            return Ok(values.to_vec());
        }
        let mut key = values.to_vec();
        key.extend_from_slice(id.as_str().as_bytes());
        if key.len() > orven_storage::tree::MAX_KEY_BYTES {
            return Err(IndexError::Limit);
        }
        Ok(key)
    }
}
