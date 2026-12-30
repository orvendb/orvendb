use crate::{
    Error,
    identifier::{CollectionId, RecordId, StoreId},
    scope::DatabaseScope,
};

#[derive(Clone, Eq, PartialEq)]
pub struct RecordReference {
    store: StoreId,
    database: DatabaseScope,
    collection: CollectionId,
    record: RecordId,
}
impl RecordReference {
    pub fn new(
        store: StoreId,
        database: DatabaseScope,
        collection: CollectionId,
        record: RecordId,
    ) -> Self {
        Self {
            store,
            database,
            collection,
            record,
        }
    }
    pub fn parse_parts(
        store: &str,
        namespace: &str,
        database: &str,
        collection: &str,
        record: &str,
    ) -> Result<Self, Error> {
        Ok(Self::new(
            store.parse()?,
            DatabaseScope {
                namespace: namespace.parse()?,
                database: database.parse()?,
            },
            collection.parse()?,
            record.parse()?,
        ))
    }
    pub fn store(&self) -> &StoreId {
        &self.store
    }
    pub fn database(&self) -> &DatabaseScope {
        &self.database
    }
    pub fn collection(&self) -> &CollectionId {
        &self.collection
    }
    pub fn record(&self) -> &RecordId {
        &self.record
    }
}
impl std::fmt::Debug for RecordReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecordReference([redacted])")
    }
}
