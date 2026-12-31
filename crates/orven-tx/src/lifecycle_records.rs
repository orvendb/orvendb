use crate::{
    DocumentSnapshot, Transaction, TransactionError,
    lifecycle_storage::{lifecycle_root, record_key},
};
use orven_core::{
    CollectionId, RecordId, Revision, cancellation::CancellationToken, page::PageReader,
};
use orven_lifecycle::{
    BranchClock, ClockMode, LifecycleState, LifecycleValue, RecordLifecycle, ValidityInterval,
};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecycleOperation {
    Schedule,
    RetainHistory,
    AssignValidity,
    ConfigurePolicy,
    MigratePolicy,
    ReadDependency,
    Transition(orven_lifecycle::LifecycleAction),
}
pub struct LifecycleRequirement {
    pub operation: LifecycleOperation,
    pub branch: orven_branch::BranchIdentity,
    pub collection: CollectionId,
    pub record: Option<RecordId>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn record_lifecycle(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<RecordLifecycle>, TransactionError> {
        let record = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &lifecycle_root("records")?,
            &record_key(collection.as_str(), id.as_str().as_bytes()),
            65536,
            cancel,
        )?
        .map(|v| RecordLifecycle::decode(&v))
        .transpose()?;
        if let Some(meta) = &record {
            let doc = self
                .record(
                    collection,
                    id,
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
                .ok_or(orven_lifecycle::LifecycleError::Missing)?;
            if doc.revision() != meta.document_revision() {
                return Err(orven_lifecycle::LifecycleError::Conflict.into());
            }
        }
        Ok(record)
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn record_lifecycle(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<RecordLifecycle>, TransactionError> {
        self.read_bytes(
            &lifecycle_root("records")?,
            &record_key(collection.as_str(), id.as_str().as_bytes()),
            65536,
            cancel,
        )?
        .map(|v| RecordLifecycle::decode(&v).map_err(TransactionError::from))
        .transpose()
    }
    pub(crate) fn authorize_lifecycle(
        &self,
        operation: LifecycleOperation,
        collection: &CollectionId,
        record: Option<&RecordId>,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
    ) -> Result<(), TransactionError> {
        if !authorize(&LifecycleRequirement {
            operation,
            branch: self.identity().branch().clone(),
            collection: collection.clone(),
            record: record.cloned(),
        }) {
            return Err(orven_lifecycle::LifecycleError::Denied.into());
        }
        Ok(())
    }
    pub(crate) fn persist_lifecycle_clock(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if self
            .branch_clock(cancel)?
            .is_none_or(|c| c.mode() == ClockMode::Authoritative)
        {
            let clock = BranchClock::new(
                ClockMode::Authoritative,
                self.clock().effective_time(),
                crate::catalog::catalog_revision()?,
            );
            self.stage_internal(
                &lifecycle_root("clock")?,
                b"clock",
                Some(&clock.encode()?),
                cancel,
            )?;
        }
        Ok(())
    }
    pub(crate) fn save_lifecycle(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        record: &mut RecordLifecycle,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let previous = self.record_lifecycle(collection, id, cancel)?;
        record.event_sequence = previous
            .as_ref()
            .map_or(0, |m| m.event_sequence)
            .checked_add(1)
            .ok_or(orven_lifecycle::LifecycleError::Limit)?;
        self.index_lifecycle_deadline(
            crate::DeadlineKind::Activation,
            collection,
            id,
            previous.as_ref(),
            record,
            cancel,
        )?;
        self.index_lifecycle_deadline(
            crate::DeadlineKind::Expiration,
            collection,
            id,
            previous.as_ref(),
            record,
            cancel,
        )?;
        self.schedule_lifecycle(collection, id, previous.as_ref(), record, cancel)?;
        self.persist_lifecycle_clock(cancel)?;
        self.append_lifecycle_event(collection, id, previous.as_ref(), record, cancel)?;
        self.stage_internal(
            &lifecycle_root("records")?,
            &record_key(collection.as_str(), id.as_str().as_bytes()),
            Some(&record.encode()?),
            cancel,
        )
    }
    pub fn assign_validity(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        expected: Revision,
        interval: ValidityInterval,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        self.authorize_lifecycle(
            LifecycleOperation::AssignValidity,
            collection,
            Some(id),
            authorize,
        )?;
        let document = self
            .document(
                collection,
                id,
                orven_document::ValueLimits::default(),
                cancel,
            )?
            .ok_or(orven_lifecycle::LifecycleError::Missing)?;
        if document.revision() != expected
            || self.record_lifecycle(collection, id, cancel)?.is_some()
        {
            return Err(orven_lifecycle::LifecycleError::Conflict.into());
        }
        let mut metadata =
            RecordLifecycle::new(expected, crate::catalog::catalog_revision()?, interval);
        self.save_lifecycle(collection, id, &mut metadata, cancel)?;
        Ok((self, metadata))
    }
    pub(crate) fn sync_lifecycle_document(
        &mut self,
        document: &orven_document::StoredDocument,
        allow_interval_change: bool,
        lifecycle_reason: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let collection = document.identity().collection();
        let id = document.identity().record();
        let existing = self.record_lifecycle(collection, id, cancel)?;
        let policy = match existing.as_ref().and_then(|m| m.policy.as_ref()) {
            Some(reference) => Some(self.lifecycle_policy_version(collection, reference, cancel)?),
            None => self.lifecycle_policy(collection, cancel)?,
        };
        if let Some(existing) = &existing
            && self
                .lifecycle_policy(collection, cancel)?
                .as_ref()
                .map(|p| &p.reference)
                != existing.policy.as_ref()
        {
            return Err(orven_lifecycle::LifecycleError::PolicyChanged.into());
        }
        let mut metadata = match existing {
            Some(meta) => meta,
            None => {
                let Some(policy) = &policy else {
                    return Ok(());
                };
                let mut meta = RecordLifecycle::new(
                    document.revision(),
                    crate::catalog::catalog_revision()?,
                    policy.interval(
                        document
                            .body()
                            .ok_or(orven_lifecycle::LifecycleError::Invalid)?,
                    )?,
                );
                meta.policy = Some(policy.reference.clone());
                meta
            }
        };
        if metadata.state == LifecycleState::Archived && !document.is_deleted() {
            return Err(orven_lifecycle::LifecycleError::Archived.into());
        }
        if metadata.state == LifecycleState::Deleted && !document.is_deleted() {
            return Err(orven_lifecycle::LifecycleError::Deleted.into());
        }
        if document.is_deleted()
            && policy
                .as_ref()
                .is_some_and(|p| !p.permits(orven_lifecycle::LifecycleAction::Delete))
        {
            return Err(orven_lifecycle::LifecycleError::Disallowed.into());
        }
        if let Some(policy) = &policy
            && !document.is_deleted()
        {
            let derived = policy.interval(
                document
                    .body()
                    .ok_or(orven_lifecycle::LifecycleError::Invalid)?,
            )?;
            if derived != metadata.interval {
                if !allow_interval_change {
                    return Err(orven_lifecycle::LifecycleError::Disallowed.into());
                }
                metadata.interval = derived;
            }
            if allow_interval_change && metadata.state == LifecycleState::Expired {
                metadata.state = LifecycleState::Enabled;
            }
        }
        if let Some(policy) = &policy
            && !document.is_deleted()
            && matches!(
                metadata.state,
                LifecycleState::Enabled | LifecycleState::Pending
            )
            && (!metadata
                .effective_interval()
                .contains(self.clock().effective_time())
                || !policy.conditions_allow(
                    document
                        .body()
                        .ok_or(orven_lifecycle::LifecycleError::Invalid)?,
                )?)
        {
            metadata.state = LifecycleState::Pending;
        }
        metadata.document = document.revision().to_bytes();
        metadata.revision = crate::catalog::catalog_revision()?.to_bytes();
        if document.is_deleted() {
            metadata.state = LifecycleState::Deleted;
            metadata.reason = lifecycle_reason.map(str::to_owned);
        }
        self.save_lifecycle(collection, id, &mut metadata, cancel)?;

        Ok(())
    }
}
