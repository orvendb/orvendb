use crate::{PendingDocumentWrite, Transaction, TransactionError};
use orven_branch::BranchIdentity;
use orven_core::{
    Revision,
    cancellation::CancellationToken,
    identifier::{CollectionId, RecordId},
    page::PageReader,
};
use orven_document::{RecordIdentity, ValueLimits};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentRevisionToken {
    identity: RecordIdentity,
    branch: BranchIdentity,
    revision: Revision,
}
impl DocumentRevisionToken {
    pub fn new(
        identity: RecordIdentity,
        branch: BranchIdentity,
        revision: Revision,
    ) -> Result<Self, TransactionError> {
        if identity.store() != branch.store_id() || identity.database() != branch.database() {
            return Err(TransactionError::ScopeMismatch);
        }
        Ok(Self {
            identity,
            branch,
            revision,
        })
    }
    pub fn identity(&self) -> &RecordIdentity {
        &self.identity
    }
    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn revision(&self) -> Revision {
        self.revision
    }
}
#[derive(Clone, Copy, Debug)]
pub enum DocumentExpectation<'a> {
    Any,
    Absent,
    Exact(&'a DocumentRevisionToken),
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn expect_document_revision(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        expected: DocumentExpectation<'_>,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if let DocumentExpectation::Exact(token) = expected
            && (token.branch() != self.identity().branch()
                || token.identity().store() != self.snapshot_root().store_id()
                || token.identity().database() != self.identity().branch().database()
                || token.identity().collection() != collection
                || token.identity().record() != id)
        {
            return Err(TransactionError::ScopeMismatch);
        }
        if matches!(expected, DocumentExpectation::Any) {
            return Ok(());
        }
        let metadata = self.document_metadata(collection, cancel)?;
        let observed = self
            .read_stored_document(&metadata, id, limits, cancel)?
            .filter(|record| !record.is_deleted())
            .map(|record| record.revision());
        let valid = match expected {
            DocumentExpectation::Any => true,
            DocumentExpectation::Absent => observed.is_none(),
            DocumentExpectation::Exact(token) => observed == Some(token.revision()),
        };
        if !valid {
            return Err(TransactionError::RevisionConflict {
                expected: match expected {
                    DocumentExpectation::Exact(token) => Some(token.revision()),
                    _ => None,
                },
                observed,
            });
        }
        Ok(())
    }
    pub fn replace_document_if(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        value: orven_core::value::DocumentValue,
        expected: DocumentExpectation<'_>,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentWrite), TransactionError> {
        self.expect_document_revision(collection, id, expected, limits, cancel)?;
        self.replace_document(collection, id, value, limits, cancel)
    }
    pub fn patch_document_if(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        operations: &[orven_document::PatchOperation],
        expected: DocumentExpectation<'_>,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentWrite), TransactionError> {
        self.expect_document_revision(collection, id, expected, limits, cancel)?;
        self.patch_document(collection, id, operations, limits, cancel)
    }
    pub fn delete_document_if(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        expected: DocumentExpectation<'_>,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentWrite), TransactionError> {
        self.expect_document_revision(collection, id, expected, limits, cancel)?;
        self.delete_document(collection, id, limits, cancel)
    }
}
