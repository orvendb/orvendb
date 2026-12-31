use crate::{Transaction, TransactionError};
use orven_core::{
    CollectionId, RecordId,
    cancellation::CancellationToken,
    clock::{AuthoritativeClock, ClockContext, Timestamp},
    page::PageReader,
};
use orven_lifecycle::{ClockTracker, LifecycleError};
use std::sync::Arc;
pub(crate) struct LifecycleCommitCheck {
    pub(crate) source: Option<Arc<dyn AuthoritativeClock>>,
    pub(crate) tracker: Arc<ClockTracker>,
    pub(crate) context: ClockContext,
    pub(crate) deadline: Option<Timestamp>,
    pub(crate) required: bool,
}
impl LifecycleCommitCheck {
    pub(crate) fn recheck(&self) -> Result<(), TransactionError> {
        if self.required
            && let ClockContext::Authoritative(floor) = self.context
        {
            let source = self.source.as_ref().ok_or(LifecycleError::Disallowed)?;
            let now = self
                .tracker
                .capture(source.as_ref(), Some(floor))?
                .context()
                .effective_time();
            if self.deadline.is_some_and(|end| now >= end) {
                return Err(LifecycleError::Expired.into());
            }
        }
        Ok(())
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn with_commit_clock(mut self, clock: Arc<dyn AuthoritativeClock>) -> Self {
        self.lifecycle_commit.source = Some(clock);
        self
    }
    pub(crate) fn guard_deadline(&mut self, end: Option<Timestamp>) {
        self.lifecycle_commit.required = true;
        if let Some(end) = end {
            self.lifecycle_commit.deadline = Some(
                self.lifecycle_commit
                    .deadline
                    .map_or(end, |old| old.min(end)),
            );
        }
    }
    pub(crate) fn guard_effective(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
    ) -> Result<(), TransactionError> {
        if !self
            .lifecycle_guards
            .iter()
            .any(|(c, r)| c == collection && r == id)
        {
            if self.lifecycle_guards.len() >= self.limits().maximum_keys() {
                return Err(LifecycleError::Limit.into());
            }
            self.lifecycle_guards.try_reserve(1)?;
            self.lifecycle_guards.push((collection.clone(), id.clone()));
        }
        Ok(())
    }
    pub(crate) fn validate_lifecycle_guards(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let guards = std::mem::take(&mut self.lifecycle_guards);
        for (collection, id) in guards {
            if !self
                .lifecycle_status(&collection, &id, cancel)?
                .is_some_and(orven_lifecycle::EffectiveValidity::is_active)
            {
                return Err(LifecycleError::ConditionFailed.into());
            }
            if let Some(meta) = self.record_lifecycle(&collection, &id, cancel)? {
                self.guard_deadline(meta.effective_interval().end());
            }
        }
        self.lifecycle_commit.context = self.clock();
        self.lifecycle_commit.recheck()
    }
}
