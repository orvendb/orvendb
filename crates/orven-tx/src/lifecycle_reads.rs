use crate::{DocumentSnapshot, Transaction, TransactionError};
use orven_core::{
    CollectionId, RecordId,
    cancellation::CancellationToken,
    clock::{AuthoritativeClock, ClockContext},
    page::PageReader,
};
use orven_lifecycle::{ClockTracker, EffectiveValidity, LifecycleError};
#[derive(Clone)]
pub struct LifecycleReadTime {
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    context: ClockContext,
}
impl LifecycleReadTime {
    pub fn context(&self) -> ClockContext {
        self.context
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub(crate) fn decision_lifecycle_time(
        &self,
        at: orven_core::clock::Timestamp,
    ) -> LifecycleReadTime {
        LifecycleReadTime {
            root: self.root().clone(),
            branch: self.branch().clone(),
            context: ClockContext::Pinned(at),
        }
    }

    pub fn historical_lifecycle_time(
        &self,
        at: orven_core::clock::Timestamp,
        cancel: &CancellationToken,
    ) -> Result<LifecycleReadTime, TransactionError> {
        cancel.check()?;
        if self.pin.reference().snapshot().is_none() {
            return Err(TransactionError::ScopeMismatch);
        }
        Ok(LifecycleReadTime {
            root: self.root().clone(),
            branch: self.branch().clone(),
            context: ClockContext::Pinned(at),
        })
    }
    pub fn capture_historical_lifecycle_time(
        &self,
        cancel: &CancellationToken,
    ) -> Result<LifecycleReadTime, TransactionError> {
        let at = match self.branch_clock(cancel)? {
            Some(clock) => clock.time(),
            None => orven_branch::BranchCatalog::open(
                self.reader,
                self.pin.reference().catalog_root(),
                cancel,
            )?
            .lookup(
                self.branch().database(),
                orven_branch::BranchSelector::Id(self.branch()),
                cancel,
            )?
            .ok_or(orven_branch::BranchError::BranchMissing)?
            .metadata()
            .created_at(),
        };
        Ok(LifecycleReadTime {
            root: self.root().clone(),
            branch: self.branch().clone(),
            context: ClockContext::Pinned(at),
        })
    }
    pub fn capture_lifecycle_time(
        &self,
        clock: &dyn AuthoritativeClock,
        tracker: &ClockTracker,
        cancel: &CancellationToken,
    ) -> Result<LifecycleReadTime, TransactionError> {
        cancel.check()?;
        let context = match self.branch_clock(cancel)? {
            Some(clock_record) => clock_record.capture(tracker, clock)?,
            None => tracker.capture(clock, None)?.context(),
        };
        Ok(LifecycleReadTime {
            root: self.root().clone(),
            branch: self.branch().clone(),
            context,
        })
    }
    pub(crate) fn check_lifecycle_time(
        &self,
        time: &LifecycleReadTime,
    ) -> Result<(), TransactionError> {
        if &time.branch != self.branch() || !time.root.same_version(self.root()) {
            return Err(LifecycleError::Denied.into());
        }
        Ok(())
    }
    fn evaluated_lifecycle(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        time: &LifecycleReadTime,
        cancel: &CancellationToken,
    ) -> Result<Option<(orven_document::StoredDocument, EffectiveValidity)>, TransactionError> {
        if &time.branch != self.branch() || !time.root.same_version(self.root()) {
            return Err(LifecycleError::Denied.into());
        }
        let Some(doc) = self.record(
            collection,
            id,
            orven_document::ValueLimits::default(),
            cancel,
        )?
        else {
            return Ok(None);
        };
        let meta = self.record_lifecycle(collection, id, cancel)?;
        let policy = match meta.as_ref().and_then(|m| m.policy.as_ref()) {
            Some(reference) => Some(self.lifecycle_policy_version(collection, reference, cancel)?),
            None => self.lifecycle_policy(collection, cancel)?,
        };
        let status =
            orven_lifecycle::evaluate_validity(&doc, meta.as_ref(), policy.as_ref(), time.context)?;
        Ok(Some((doc, status)))
    }
    pub(crate) fn base_lifecycle_status(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        time: &LifecycleReadTime,
        cancel: &CancellationToken,
    ) -> Result<Option<EffectiveValidity>, TransactionError> {
        Ok(self
            .evaluated_lifecycle(collection, id, time, cancel)?
            .map(|(_, status)| status))
    }
    pub fn effective_document(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        time: &LifecycleReadTime,
        cancel: &CancellationToken,
    ) -> Result<Option<orven_document::StoredDocument>, TransactionError> {
        if self
            .lifecycle_status(collection, id, time, cancel)?
            .is_some_and(EffectiveValidity::is_active)
        {
            self.document(
                collection,
                id,
                orven_document::ValueLimits::default(),
                cancel,
            )
        } else {
            Ok(None)
        }
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn base_lifecycle_status(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<EffectiveValidity>, TransactionError> {
        let collection_meta = self.document_metadata(collection, cancel)?;
        let Some(doc) = self.read_stored_document(
            &collection_meta,
            id,
            orven_document::ValueLimits::default(),
            cancel,
        )?
        else {
            return Ok(None);
        };
        let meta = self.record_lifecycle(collection, id, cancel)?;
        let policy = match meta.as_ref().and_then(|m| m.policy.as_ref()) {
            Some(reference) => Some(self.lifecycle_policy_version(collection, reference, cancel)?),
            None => self.lifecycle_policy(collection, cancel)?,
        };
        if let Some(meta) = &meta
            && matches!(
                meta.state,
                orven_lifecycle::LifecycleState::Enabled | orven_lifecycle::LifecycleState::Pending
            )
        {
            let now = self.clock().effective_time();
            let interval = meta.effective_interval();
            let next = interval
                .start()
                .into_iter()
                .chain(interval.end())
                .filter(|t| *t > now)
                .min();
            if let Some(next) = next {
                self.guard_deadline(Some(next));
            }
        }
        Ok(Some(orven_lifecycle::evaluate_validity(
            &doc,
            meta.as_ref(),
            policy.as_ref(),
            self.clock(),
        )?))
    }
    pub fn effective_document(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<orven_document::StoredDocument>, TransactionError> {
        if self
            .lifecycle_status(collection, id, cancel)?
            .is_some_and(EffectiveValidity::is_active)
        {
            self.guard_effective(collection, id)?;
            self.document(
                collection,
                id,
                orven_document::ValueLimits::default(),
                cancel,
            )
        } else {
            Ok(None)
        }
    }
}

impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_status(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        time: &LifecycleReadTime,
        cancel: &CancellationToken,
    ) -> Result<Option<EffectiveValidity>, TransactionError> {
        let record = crate::dependency_storage::dependency_record(self.branch(), collection, id)?;
        self.dependency_validity(&record, time, cancel)
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn lifecycle_status(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<EffectiveValidity>, TransactionError> {
        let record =
            crate::dependency_storage::dependency_record(self.identity().branch(), collection, id)?;
        self.dependency_validity(&record, cancel)
    }
}
