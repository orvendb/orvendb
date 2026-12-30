use crate::{
    DocumentBatchLimits, DocumentInput, PendingDocumentBatch, Transaction, TransactionError,
};
use orven_branch::BranchIdentity;
use orven_core::{cancellation::CancellationToken, identifier::CollectionId, page::PageReader};
use orven_document::{JsonLimits, ValueLimits, parse_json_documents};

pub struct PendingJsonlImport {
    pub lines: orven_document::JsonlBatchReport,
    writes: PendingDocumentBatch,
}
impl PendingJsonlImport {
    pub fn atomicity(&self) -> crate::MutationAtomicity {
        crate::MutationAtomicity::SingleTransaction
    }
    pub fn committed(
        &self,
        receipt: &crate::CommitReceipt,
    ) -> Result<Vec<crate::CommittedDocumentRevision>, TransactionError> {
        self.writes.committed(receipt)
    }
}

pub struct ImportTarget {
    pub branch: BranchIdentity,
    pub collection: CollectionId,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn import_jsonl_batch(
        self,
        target: &ImportTarget,
        batch: orven_document::JsonlBatch,
        limits: ValueLimits,
        batch_limits: DocumentBatchLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingJsonlImport), TransactionError> {
        if self.identity().branch() != &target.branch {
            return Err(TransactionError::ScopeMismatch);
        }
        let (records, lines) = batch.into_parts();
        if lines.stopped_on_error || records.is_empty() {
            return Err(orven_document::DocumentError::Missing.into());
        }
        let mut input = Vec::new();
        input.try_reserve_exact(records.len())?;
        for record in records {
            input.push(DocumentInput {
                id: record.id,
                value: record.body.into_value(),
            });
        }
        let (transaction, writes) =
            self.insert_documents(&target.collection, input, limits, batch_limits, cancel)?;
        Ok((transaction, PendingJsonlImport { lines, writes }))
    }
    pub fn import_json_documents(
        self,
        target: &ImportTarget,
        bytes: &[u8],
        limits: ValueLimits,
        json: JsonLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentBatch), TransactionError> {
        if self.identity().branch() != &target.branch {
            return Err(TransactionError::ScopeMismatch);
        }
        cancel.check()?;
        let records = parse_json_documents(bytes, limits, json)?;
        let mut input = Vec::new();
        input.try_reserve_exact(records.len())?;
        for record in records {
            input.push(DocumentInput {
                id: record.id,
                value: record.body.into_value(),
            });
        }
        self.insert_documents(
            &target.collection,
            input,
            limits,
            DocumentBatchLimits {
                maximum_records: json.maximum_records,
                maximum_input_bytes: json.maximum_file_bytes,
            },
            cancel,
        )
    }
}
