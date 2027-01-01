use crate::TransactionError;
use orven_branch::{BranchIdentity, RootPin};
use orven_catalog::{
    CatalogError, CatalogRoots, CatalogView, CollectionSchema, CollectionSelector, RootKey,
    schema_root_key, schema_version_key,
};
use orven_core::{
    cancellation::CancellationToken,
    identifier::{CollectionId, RecordId},
    page::PageReader,
};
use orven_document::{StoredDocument, ValueLimits};
use orven_storage::tree::{LookupValue, OverflowReadLimits, TreeReader, TreeRoot};

pub struct DocumentSnapshot<'reader, 'source, R: PageReader + ?Sized> {
    pub(crate) reader: &'reader TreeReader<'source, R>,
    pub(crate) pin: &'reader RootPin,
    pub(crate) dependency_memo:
        std::sync::Mutex<Option<crate::dependency_reads::DependencyValidityMemo>>,
    branch: BranchIdentity,
}
pub(crate) fn snapshot_bytes<R: PageReader + ?Sized>(
    reader: &TreeReader<'_, R>,
    root: &TreeRoot,
    tree: &RootKey,
    key: &[u8],
    maximum: usize,
    cancel: &CancellationToken,
) -> Result<Option<Vec<u8>>, TransactionError> {
    let Some(data) = CatalogRoots::lookup(reader, root, tree, cancel)? else {
        return Ok(None);
    };
    match reader.lookup_root(&data, key, cancel)? {
        None => Ok(None),
        Some(LookupValue::Inline(bytes)) => {
            if bytes.len() > maximum {
                return Err(TransactionError::Limit);
            }
            Ok(Some(bytes.into_vec()))
        }
        Some(LookupValue::Overflow(descriptor)) => {
            if descriptor.byte_length() > maximum as u64 {
                return Err(TransactionError::Limit);
            }
            Ok(Some(reader.read_overflow(
                descriptor,
                OverflowReadLimits::new(maximum as u64, descriptor.page_count())?,
                cancel,
            )?))
        }
    }
}
impl<'reader, 'source, R: PageReader + ?Sized> DocumentSnapshot<'reader, 'source, R> {
    pub fn new(
        reader: &'reader TreeReader<'source, R>,
        pin: &'reader RootPin,
    ) -> Result<Self, TransactionError> {
        let branch = pin
            .reference()
            .branch()
            .ok_or(TransactionError::ScopeMismatch)?
            .clone();
        if branch.database() != pin.root().database() || branch.store_id() != pin.root().store_id()
        {
            return Err(TransactionError::ScopeMismatch);
        }
        Ok(Self {
            dependency_memo: std::sync::Mutex::new(None),
            reader,
            pin,
            branch,
        })
    }
    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn root(&self) -> &TreeRoot {
        self.pin.root()
    }
    pub fn schema_version(
        &self,
        collection: &CollectionId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<CollectionSchema>, TransactionError> {
        if !(1..=1024).contains(&version) {
            return Err(TransactionError::Limit);
        }
        CatalogView::new(self.reader, self.pin.root())
            .collection(CollectionSelector::Id(collection), cancel)?
            .ok_or(CatalogError::Missing)?;
        let Some(bytes) = snapshot_bytes(
            self.reader,
            self.pin.root(),
            &schema_root_key()?,
            &schema_version_key(collection, version),
            131072,
            cancel,
        )?
        else {
            return Ok(None);
        };
        let schema = CollectionSchema::decode(&bytes)?;
        if schema.scope() != self.pin.root().database()
            || schema.collection() != collection
            || schema.identity().version().get() != version
        {
            return Err(CatalogError::Encoding.into());
        }
        Ok(Some(schema))
    }
    pub(crate) fn record(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<Option<StoredDocument>, TransactionError> {
        let metadata = CatalogView::new(self.reader, self.pin.root())
            .collection(CollectionSelector::Id(collection), cancel)?
            .ok_or(CatalogError::Missing)?;
        let Some(bytes) = snapshot_bytes(
            self.reader,
            self.pin.root(),
            &metadata.data_root_key()?,
            id.as_str().as_bytes(),
            limits.maximum_bytes.saturating_add(1024),
            cancel,
        )?
        else {
            return Ok(None);
        };
        let record = StoredDocument::decode(&bytes, limits)?;
        if record.identity().store() != self.pin.root().store_id()
            || record.identity().database() != self.pin.root().database()
            || record.identity().collection() != collection
            || record.identity().record() != id
        {
            return Err(TransactionError::ScopeMismatch);
        }
        if let Some(identity) = record.schema() {
            let schema = self
                .schema_version(collection, identity.version().get(), cancel)?
                .ok_or(CatalogError::Encoding)?;
            if schema.identity() != identity {
                return Err(CatalogError::Encoding.into());
            }
            if let Some(body) = record.body() {
                schema.definition().validate(body.value(), limits)?;
            }
        }
        Ok(Some(record))
    }
    pub fn document(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<Option<StoredDocument>, TransactionError> {
        Ok(self
            .record(collection, id, limits, cancel)?
            .filter(|document| !document.is_deleted()))
    }
}
