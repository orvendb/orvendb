use crate::{CatalogError, CollectionMetadata, RootKey, RootKind};
use orven_core::{
    Revision, identifier::CollectionId, scope::DatabaseScope, value::DocumentValue as V,
};
use orven_document::{
    DocumentError, SchemaDefinition, SchemaIdentity, ValueLimits, decode_value, encode_value,
};
use std::collections::BTreeMap;

impl From<DocumentError> for CatalogError {
    fn from(error: DocumentError) -> Self {
        Self::Document(error)
    }
}
pub fn schema_root_key() -> Result<RootKey, CatalogError> {
    RootKey::new(RootKind::Internal, "orven_schemas_v1")
}
pub fn schema_version_key(collection: &CollectionId, version: u64) -> Vec<u8> {
    let mut key = vec![b'S'];
    key.extend_from_slice(collection.as_str().as_bytes());
    key.extend_from_slice(&version.to_be_bytes());
    key
}
pub fn schema_active_key(collection: &CollectionId) -> Vec<u8> {
    let mut key = vec![b'A'];
    key.extend_from_slice(collection.as_str().as_bytes());
    key
}
#[derive(Clone, Debug, PartialEq)]
pub struct CollectionSchema {
    scope: DatabaseScope,
    collection: CollectionId,
    identity: SchemaIdentity,
    definition: SchemaDefinition,
}
impl CollectionSchema {
    pub fn new(
        collection: &CollectionMetadata,
        definition: SchemaDefinition,
        revision: Revision,
    ) -> Result<Self, CatalogError> {
        Ok(Self {
            scope: collection.scope().clone(),
            collection: collection.id().clone(),
            identity: SchemaIdentity::new(definition.version().get(), revision)?,
            definition,
        })
    }
    pub fn scope(&self) -> &DatabaseScope {
        &self.scope
    }
    pub fn collection(&self) -> &CollectionId {
        &self.collection
    }
    pub fn identity(&self) -> SchemaIdentity {
        self.identity
    }
    pub fn definition(&self) -> &SchemaDefinition {
        &self.definition
    }
    pub fn encode(&self) -> Result<Vec<u8>, CatalogError> {
        Ok(encode_value(
            &V::Object(BTreeMap::from([
                (
                    "namespace".into(),
                    V::String(self.scope.namespace.as_str().into()),
                ),
                (
                    "database".into(),
                    V::String(self.scope.database.as_str().into()),
                ),
                (
                    "collection".into(),
                    V::String(self.collection.as_str().into()),
                ),
                (
                    "revision".into(),
                    V::Binary(self.identity.revision().to_bytes().to_vec()),
                ),
                ("definition".into(), V::Binary(self.definition.encode()?)),
            ])),
            Self::limits(),
        )?)
    }
    pub fn limits() -> ValueLimits {
        ValueLimits {
            maximum_bytes: 131072,
            maximum_binary_bytes: 65536,
            maximum_nodes: 1024,
            maximum_working_bytes: 1_048_576,
            ..ValueLimits::default()
        }
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, CatalogError> {
        let V::Object(mut root) = decode_value(bytes, Self::limits())? else {
            return Err(CatalogError::Encoding);
        };
        if root.len() != 5 {
            return Err(CatalogError::Encoding);
        }
        let Some(V::String(namespace)) = root.remove("namespace") else {
            return Err(CatalogError::Encoding);
        };
        let Some(V::String(database)) = root.remove("database") else {
            return Err(CatalogError::Encoding);
        };
        let Some(V::String(collection)) = root.remove("collection") else {
            return Err(CatalogError::Encoding);
        };
        let Some(V::Binary(revision)) = root.remove("revision") else {
            return Err(CatalogError::Encoding);
        };
        let Some(V::Binary(definition)) = root.remove("definition") else {
            return Err(CatalogError::Encoding);
        };
        let definition = SchemaDefinition::decode(&definition)?;
        let revision =
            Revision::try_from(revision.as_slice()).map_err(|_| CatalogError::Encoding)?;
        let scope = DatabaseScope {
            namespace: namespace.parse().map_err(|_| CatalogError::Encoding)?,
            database: database.parse().map_err(|_| CatalogError::Encoding)?,
        };
        let collection = collection.parse().map_err(|_| CatalogError::Encoding)?;
        Ok(Self {
            scope,
            collection,
            identity: SchemaIdentity::new(definition.version().get(), revision)?,
            definition,
        })
    }
}
