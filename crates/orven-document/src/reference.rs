use crate::DocumentError;
use orven_core::{
    RecordReference,
    identifier::{CollectionId, StoreId},
    scope::DatabaseScope,
    value::DocumentValue as V,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReferenceTarget {
    pub store: StoreId,
    pub database: DatabaseScope,
    pub collection: CollectionId,
}
impl ReferenceTarget {
    pub fn accepts(&self, reference: &RecordReference) -> bool {
        &self.store == reference.store()
            && &self.database == reference.database()
            && &self.collection == reference.collection()
    }
    pub(crate) fn to_value(&self) -> V {
        V::Object(BTreeMap::from([
            ("store".into(), V::String(self.store.as_str().into())),
            (
                "namespace".into(),
                V::String(self.database.namespace.as_str().into()),
            ),
            (
                "database".into(),
                V::String(self.database.database.as_str().into()),
            ),
            (
                "collection".into(),
                V::String(self.collection.as_str().into()),
            ),
        ]))
    }
    pub(crate) fn from_value(value: &V) -> Result<Self, DocumentError> {
        let V::Object(fields) = value else {
            return Err(DocumentError::Encoding);
        };
        if fields.len() != 4 {
            return Err(DocumentError::Encoding);
        }
        let text = |key: &str| {
            if let Some(V::String(value)) = fields.get(key) {
                Ok(value.as_str())
            } else {
                Err(DocumentError::Encoding)
            }
        };
        Ok(Self {
            store: text("store")?
                .parse()
                .map_err(|_| DocumentError::Encoding)?,
            database: DatabaseScope {
                namespace: text("namespace")?
                    .parse()
                    .map_err(|_| DocumentError::Encoding)?,
                database: text("database")?
                    .parse()
                    .map_err(|_| DocumentError::Encoding)?,
            },
            collection: text("collection")?
                .parse()
                .map_err(|_| DocumentError::Encoding)?,
        })
    }
}
