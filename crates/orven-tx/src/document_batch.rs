use crate::{
    CommitReceipt, CommittedDocumentRevision, PendingDocumentWrite, Transaction, TransactionError,
};
use orven_core::{
    cancellation::CancellationToken,
    identifier::{CollectionId, RecordId},
    page::PageReader,
    value::DocumentValue,
};
use orven_document::{DocumentError, ValueLimits, measure_value};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MutationAtomicity {
    SingleTransaction,
}
#[derive(Clone, Copy, Debug)]
pub struct DocumentBatchLimits {
    pub maximum_records: usize,
    pub maximum_input_bytes: usize,
}
impl Default for DocumentBatchLimits {
    fn default() -> Self {
        Self {
            maximum_records: 256,
            maximum_input_bytes: 16_777_216,
        }
    }
}
impl DocumentBatchLimits {
    pub fn validate(self) -> Result<(), TransactionError> {
        if self.maximum_records == 0
            || self.maximum_records > 256
            || self.maximum_input_bytes == 0
            || self.maximum_input_bytes > 67_108_864
        {
            return Err(TransactionError::Limit);
        }
        Ok(())
    }
}
pub struct DocumentInput {
    pub id: Option<RecordId>,
    pub value: DocumentValue,
}
pub struct PendingDocumentBatch {
    pub(crate) writes: Vec<PendingDocumentWrite>,
}
impl PendingDocumentBatch {
    pub fn writes(&self) -> &[PendingDocumentWrite] {
        &self.writes
    }
    pub fn atomicity(&self) -> MutationAtomicity {
        MutationAtomicity::SingleTransaction
    }
    pub fn committed(
        &self,
        receipt: &CommitReceipt,
    ) -> Result<Vec<CommittedDocumentRevision>, TransactionError> {
        let mut revisions = Vec::new();
        revisions.try_reserve_exact(self.writes.len())?;
        for write in &self.writes {
            revisions.push(write.committed(receipt)?);
        }
        Ok(revisions)
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn insert_documents(
        self,
        collection: &CollectionId,
        records: Vec<DocumentInput>,
        limits: ValueLimits,
        batch: DocumentBatchLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentBatch), TransactionError> {
        batch.validate()?;
        if records.is_empty() || records.len() > batch.maximum_records {
            return Err(TransactionError::Limit);
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut bytes = 0usize;
        for record in &records {
            cancel.check()?;
            if let Some(id) = &record.id
                && !ids.insert(id)
            {
                return Err(DocumentError::Conflict.into());
            }
            bytes = bytes
                .checked_add(
                    measure_value(&record.value, limits)?
                        .encoded_bytes
                        .saturating_add(1024),
                )
                .filter(|bytes| {
                    *bytes <= batch.maximum_input_bytes
                        && *bytes
                            <= self
                                .limits()
                                .maximum_bytes()
                                .saturating_sub(self.tracked_bytes())
                })
                .ok_or(TransactionError::Limit)?;
        }
        let mut writes = Vec::new();
        writes.try_reserve_exact(records.len())?;
        let mut transaction = self;
        for record in records {
            let (next, write) =
                transaction.insert_document(collection, record.id, record.value, limits, cancel)?;
            transaction = next;
            writes.push(write);
        }
        Ok((transaction, PendingDocumentBatch { writes }))
    }
}
