use crate::{
    DocumentScanBatch, DocumentScanCursor, DocumentScanLimits, Transaction, TransactionError,
};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_document::ValueLimits;
use std::collections::BTreeSet;
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn scan_documents(
        &mut self,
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
            !c.root.same_version(self.snapshot_root())
                || &c.branch != self.identity().branch()
                || &c.collection != collection
        }) {
            return Err(TransactionError::ScopeMismatch);
        }
        let metadata = self.document_metadata(collection, cancel)?;
        let root = metadata.data_root_key()?;
        let keys = if orven_catalog::CatalogRoots::lookup(
            self.reader(),
            self.snapshot_root(),
            &root,
            cancel,
        )?
        .is_none()
        {
            if self.roots.get(&root).is_none_or(|r| !r.local().is_empty()) {
                return Err(orven_catalog::CatalogError::Missing.into());
            }
            crate::document_scan::DocumentKeys {
                keys: Vec::new(),
                more: false,
            }
        } else {
            crate::document_scan::document_keys(
                self.reader(),
                self.snapshot_root(),
                &root,
                cursor.map(|c| &c.after),
                limits,
                cancel,
            )?
        };
        let mut selected: BTreeSet<RecordId> = keys.keys.into_iter().collect();
        let mut more = keys.more;
        for entry in self.write_set().iter().filter(|e| e.root_key() == &root) {
            cancel.check()?;
            let id = std::str::from_utf8(entry.key())
                .map_err(|_| orven_document::DocumentError::Encoding)?
                .parse::<RecordId>()
                .map_err(|_| orven_document::DocumentError::InvalidId)?;
            if cursor.is_none_or(|c| id > c.after) {
                selected.insert(id);
                if selected.len() > limits.maximum_records {
                    selected.pop_last();
                    more = true;
                }
            }
        }
        let mut records = Vec::new();
        records.try_reserve_exact(selected.len())?;
        let mut bytes = 0usize;
        let mut examined = 0;
        let mut after = cursor.map(|c| c.after.clone());
        for id in selected {
            cancel.check()?;
            if let Some(record) = self.document(collection, &id, values, cancel)? {
                let size = record
                    .body()
                    .ok_or(orven_document::DocumentError::Missing)?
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
                root: self.snapshot_root().clone(),
                branch: self.identity().branch().clone(),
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
