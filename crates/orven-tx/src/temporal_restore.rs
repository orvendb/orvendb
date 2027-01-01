use crate::temporal_authority::{TemporalCommitAuthority, actor};
use crate::{
    DocumentSnapshot, PendingDocumentWrite, TemporalAuthorizer, TemporalError, TemporalOperation,
    TemporalRequirement, Transaction, TransactionError,
};
use orven_branch::{RootPin, RootRegistry};
use orven_core::{
    CollectionId, RecordId, Revision, cancellation::CancellationToken, page::PageReader,
};
use orven_document::ValueLimits;
use std::sync::Arc;
pub struct RestoreRecord {
    pub collection: CollectionId,
    pub record: RecordId,
    pub expected_current: Option<Revision>,
}
impl<'r, 's, R: PageReader + ?Sized> Transaction<'r, 's, R> {
    pub fn restore_record(
        mut self,
        registry: &RootRegistry,
        source: RootPin,
        request: RestoreRecord,
        authority: Arc<dyn TemporalAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentWrite), TransactionError> {
        cancel.check()?;
        if !self.uses_registry(registry)
            || !registry.owns_pin(&source)
            || source.reference().snapshot().is_none()
        {
            return Err(TransactionError::ScopeMismatch);
        }
        let historical = DocumentSnapshot::new(self.reader, &source)?;
        let current = DocumentSnapshot::new(self.reader, &self.pin)?;
        historical.comparison_scope(&current)?;
        let actor = actor(authority.as_ref())?;
        let make = |operation, branch| TemporalRequirement {
            operation,
            branch,
            collection: request.collection.clone(),
            record: Some(request.record.clone()),
            field: None,
            conflict: None,
        };
        let requirements = vec![
            make(TemporalOperation::ReadHistory, historical.branch().clone()),
            make(TemporalOperation::Restore, self.identity().branch().clone()),
        ];
        if requirements.iter().any(|r| !authority.authorize(r)) {
            return Err(TemporalError::Denied.into());
        }
        let old = historical
            .comparison_record(&request.collection, &request.record, cancel)?
            .filter(|d| !d.is_deleted())
            .ok_or(orven_document::DocumentError::Missing)?;
        let old_revision = old.revision();
        let metadata = self.document_metadata(&request.collection, cancel)?;
        if metadata.is_retired() {
            return Err(orven_catalog::CatalogError::Missing.into());
        }
        let current =
            self.read_stored_document(&metadata, &request.record, ValueLimits::default(), cancel)?;
        let observed = current.as_ref().map(|d| d.revision());
        if observed != request.expected_current {
            return Err(TransactionError::RevisionConflict {
                expected: request.expected_current,
                observed,
            });
        }
        if current.as_ref().is_some_and(|d| !d.is_deleted())
            && !self
                .lifecycle_status(&request.collection, &request.record, cancel)?
                .is_some_and(orven_lifecycle::EffectiveValidity::is_active)
        {
            return Err(orven_lifecycle::LifecycleError::ConditionFailed.into());
        }
        let body = old
            .into_body()
            .ok_or(orven_document::DocumentError::Missing)?
            .into_value();
        let (mut transaction, pending) = if current.is_some_and(|d| !d.is_deleted()) {
            self.replace_document(
                &request.collection,
                &request.record,
                body,
                ValueLimits::default(),
                cancel,
            )?
        } else {
            self.insert_document(
                &request.collection,
                Some(request.record.clone()),
                body,
                ValueLimits::default(),
                cancel,
            )?
        };
        if pending.staged_revision() == old_revision
            || Some(pending.staged_revision()) == request.expected_current
        {
            return Err(TransactionError::Poisoned);
        }
        let metadata = transaction.document_metadata(&request.collection, cancel)?;
        let restored = transaction
            .read_stored_document(&metadata, &request.record, ValueLimits::default(), cancel)?
            .ok_or(TransactionError::Poisoned)?;
        transaction.validate_temporal_unique(&request.collection, &restored, cancel)?;
        transaction.guard_effective(&request.collection, &request.record)?;
        transaction.guard_temporal_authority(TemporalCommitAuthority {
            registry: registry.clone(),
            heads: vec![transaction.expected.clone()],
            pins: vec![source],
            authority,
            actor,
            requirements,
        })?;
        Ok((transaction, pending))
    }
}
