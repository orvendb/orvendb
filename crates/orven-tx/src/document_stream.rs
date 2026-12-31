use crate::{DocumentScanLimits, DocumentSnapshot, TransactionError};
use orven_branch::BranchIdentity;
use orven_catalog::{CatalogError, CatalogView, CollectionSelector};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_document::{StoredDocument, ValueLimits};
use orven_storage::tree::TreeRoot;
#[derive(Clone)]
pub struct DocumentScanCursor {
    pub(crate) root: TreeRoot,
    pub(crate) branch: BranchIdentity,
    pub(crate) collection: CollectionId,
    pub(crate) after: RecordId,
}
impl DocumentScanCursor {
    pub fn after(&self) -> &RecordId {
        &self.after
    }
}
pub struct DocumentScanBatch {
    pub records: Vec<StoredDocument>,
    pub next: Option<DocumentScanCursor>,
    pub examined: usize,
    pub memory_bytes: usize,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn scan_documents(
        &self,
        collection: &CollectionId,
        cursor: Option<&DocumentScanCursor>,
        limits: DocumentScanLimits,
        values: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<DocumentScanBatch, TransactionError> {
        limits.validate()?;
        values.validate()?;
        cancel.check()?;
        if cursor.is_some_and(|c| {
            !c.root.same_version(self.root())
                || &c.branch != self.branch()
                || &c.collection != collection
        }) {
            return Err(TransactionError::ScopeMismatch);
        }
        let metadata = CatalogView::new(self.reader, self.root())
            .collection(CollectionSelector::Id(collection), cancel)?
            .ok_or(CatalogError::Missing)?;
        let keys = crate::document_scan::document_keys(
            self.reader,
            self.root(),
            &metadata.data_root_key()?,
            cursor.map(|c| &c.after),
            limits,
            cancel,
        )?;
        let mut records = Vec::new();
        records.try_reserve_exact(keys.keys.len())?;
        let mut after = cursor.map(|c| c.after.clone());
        let mut examined = 0;
        let mut bytes = 0usize;
        let mut more = keys.more;
        for id in keys.keys {
            cancel.check()?;
            let record = self
                .record(collection, &id, values, cancel)?
                .ok_or(CatalogError::Encoding)?;
            if !record.is_deleted() {
                let size = record
                    .body()
                    .ok_or(CatalogError::Encoding)?
                    .footprint()
                    .estimated_memory_bytes
                    .saturating_add(1024);
                if bytes.saturating_add(size) > limits.maximum_bytes {
                    if examined == 0 {
                        return Err(TransactionError::Limit);
                    }
                    more = true;
                    break;
                }
                bytes = bytes.saturating_add(size);
                records.push(record);
            }
            after = Some(id);
            examined += 1;
        }
        let next = if more {
            Some(DocumentScanCursor {
                root: self.root().clone(),
                branch: self.branch().clone(),
                collection: collection.clone(),
                after: after.ok_or(TransactionError::Limit)?,
            })
        } else {
            None
        };
        Ok(DocumentScanBatch {
            records,
            next,
            examined,
            memory_bytes: bytes,
        })
    }
}
