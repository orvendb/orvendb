use crate::DocumentError;
use orven_core::{
    identifier::{CollectionId, RecordId, StoreId},
    scope::DatabaseScope,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordIdentity {
    store: StoreId,
    database: DatabaseScope,
    collection: CollectionId,
    record: RecordId,
}
impl RecordIdentity {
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
    pub fn same_collection(&self, other: &Self) -> bool {
        self.store == other.store
            && self.database == other.database
            && self.collection == other.collection
    }
}
pub fn supplied_record_id(value: &str) -> Result<RecordId, DocumentError> {
    value.parse().map_err(|_| DocumentError::InvalidId)
}
pub fn generate_record_id() -> Result<RecordId, DocumentError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| orven_core::Error::with_source(orven_core::ErrorKind::Io, error))?;
    supplied_record_id(&format!("rec_{:032x}", u128::from_be_bytes(bytes)))
}
