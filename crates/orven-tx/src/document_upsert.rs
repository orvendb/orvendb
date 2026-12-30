use crate::{DocumentExpectation, PendingDocumentWrite, Transaction, TransactionError};
use orven_core::{
    cancellation::CancellationToken,
    identifier::{CollectionId, RecordId},
    page::PageReader,
    value::DocumentValue,
};
use orven_document::ValueLimits;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpsertAction {
    Inserted,
    Replaced,
}
pub struct PendingUpsert {
    pub action: UpsertAction,
    pub write: PendingDocumentWrite,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn upsert_document(
        self,
        collection: &CollectionId,
        id: &RecordId,
        value: DocumentValue,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingUpsert), TransactionError> {
        self.upsert_document_if(
            collection,
            id,
            value,
            DocumentExpectation::Any,
            limits,
            cancel,
        )
    }
    pub fn upsert_document_if(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        value: DocumentValue,
        expected: DocumentExpectation<'_>,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingUpsert), TransactionError> {
        self.expect_document_revision(collection, id, expected, limits, cancel)?;
        let metadata = self.document_metadata(collection, cancel)?;
        let exists = self
            .read_stored_document(&metadata, id, limits, cancel)?
            .is_some_and(|record| !record.is_deleted());
        let (transaction, write) = if exists {
            self.replace_document(collection, id, value, limits, cancel)?
        } else {
            self.insert_document(collection, Some(id.clone()), value, limits, cancel)?
        };
        Ok((
            transaction,
            PendingUpsert {
                action: if exists {
                    UpsertAction::Replaced
                } else {
                    UpsertAction::Inserted
                },
                write,
            },
        ))
    }
}
