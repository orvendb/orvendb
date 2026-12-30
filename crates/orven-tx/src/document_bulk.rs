use crate::{DocumentBatchLimits, PendingDocumentBatch, Transaction, TransactionError};
use orven_core::{
    cancellation::CancellationToken,
    identifier::{CollectionId, RecordId},
    page::PageReader,
};
use orven_document::{DocumentError, DocumentPredicate, PatchOperation, ValueLimits};

pub struct BulkPatch<'a> {
    pub ids: &'a [RecordId],
    pub predicate: &'a DocumentPredicate,
    pub operations: &'a [PatchOperation],
}
pub struct BulkDelete<'a> {
    pub ids: &'a [RecordId],
    pub predicate: &'a DocumentPredicate,
}
pub(crate) fn validate_bulk_ids(
    ids: &[RecordId],
    limits: DocumentBatchLimits,
) -> Result<(), TransactionError> {
    limits.validate()?;
    if ids.is_empty() || ids.len() > limits.maximum_records {
        return Err(TransactionError::Limit);
    }
    let mut seen = std::collections::BTreeSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(DocumentError::Conflict.into());
        }
    }
    Ok(())
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn bulk_patch_documents(
        self,
        collection: &CollectionId,
        request: BulkPatch<'_>,
        limits: ValueLimits,
        batch: DocumentBatchLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentBatch), TransactionError> {
        validate_bulk_ids(request.ids, batch)?;
        if request.operations.is_empty() || request.operations.len() > 256 {
            return Err(TransactionError::Limit);
        }
        let mut transaction = self;
        let mut writes = Vec::new();
        writes.try_reserve_exact(request.ids.len())?;
        let mut bytes = 0usize;
        for id in request.ids {
            cancel.check()?;
            let remaining = batch.maximum_input_bytes.saturating_sub(bytes);
            if remaining <= 1024 {
                return Err(TransactionError::Limit);
            }
            let bounded = ValueLimits {
                maximum_bytes: limits.maximum_bytes.min(remaining - 1024),
                ..limits
            };
            let document = transaction
                .document(collection, id, bounded, cancel)?
                .ok_or(DocumentError::Missing)?;
            let body = document.body().ok_or(DocumentError::Missing)?;
            bytes = bytes.saturating_add(body.footprint().encoded_bytes + 1024);
            let matched = request.predicate.matches(body)?;
            drop(document);
            if matched {
                let (next, write) = transaction.patch_document(
                    collection,
                    id,
                    request.operations,
                    limits,
                    cancel,
                )?;
                transaction = next;
                writes.push(write);
            }
        }
        Ok((transaction, PendingDocumentBatch { writes }))
    }
    pub fn bulk_delete_documents(
        self,
        collection: &CollectionId,
        request: BulkDelete<'_>,
        limits: ValueLimits,
        batch: DocumentBatchLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentBatch), TransactionError> {
        validate_bulk_ids(request.ids, batch)?;
        let mut transaction = self;
        let mut writes = Vec::new();
        writes.try_reserve_exact(request.ids.len())?;
        let mut bytes = 0usize;
        for id in request.ids {
            cancel.check()?;
            let remaining = batch.maximum_input_bytes.saturating_sub(bytes);
            if remaining <= 1024 {
                return Err(TransactionError::Limit);
            }
            let bounded = ValueLimits {
                maximum_bytes: limits.maximum_bytes.min(remaining - 1024),
                ..limits
            };
            let document = transaction
                .document(collection, id, bounded, cancel)?
                .ok_or(DocumentError::Missing)?;
            let body = document.body().ok_or(DocumentError::Missing)?;
            bytes = bytes.saturating_add(body.footprint().encoded_bytes + 1024);
            let matched = request.predicate.matches(body)?;
            drop(document);
            if matched {
                let (next, write) = transaction.delete_document(collection, id, limits, cancel)?;
                transaction = next;
                writes.push(write);
            }
        }
        Ok((transaction, PendingDocumentBatch { writes }))
    }
}
