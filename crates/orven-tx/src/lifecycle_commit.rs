use crate::{Transaction, TransactionError};
use orven_core::{
    CollectionId, RecordId,
    cancellation::CancellationToken,
    clock::{AuthoritativeClock, ClockContext, Timestamp},
    page::PageReader,
};
use orven_lifecycle::{ClockTracker, LifecycleError};
use orven_state::StateValue;
use std::sync::Arc;
pub(crate) struct LifecycleCommitCheck {
    pub(crate) decision_checks: Vec<crate::decision_authority::DecisionCommitCheck>,
    pub(crate) temporal_authorities: Vec<crate::temporal_authority::TemporalCommitAuthority>,
    pub(crate) state_authorities: Vec<crate::state_commit::StateCommitAuthority>,
    pub(crate) state_deadline: Option<crate::state_guards::StateDeadline>,
    pub(crate) source: Option<Arc<dyn AuthoritativeClock>>,
    pub(crate) tracker: Arc<ClockTracker>,
    pub(crate) context: ClockContext,
    pub(crate) deadline: Option<Timestamp>,
    pub(crate) required: bool,
}
impl LifecycleCommitCheck {
    pub(crate) fn recheck(&self) -> Result<(), TransactionError> {
        for check in &self.decision_checks {
            check.recheck()?;
        }
        for authority in &self.temporal_authorities {
            authority.recheck()?;
        }
        for authority in &self.state_authorities {
            authority.recheck()?;
        }
        if self.required {
            let now = match self.context {
                ClockContext::Authoritative(floor) => {
                    let source =
                        self.source
                            .as_ref()
                            .ok_or_else(|| match &self.state_deadline {
                                Some(state) => {
                                    TransactionError::from(orven_state::StateError::rejected(
                                        &state.rule,
                                        None,
                                        orven_state::StateGuardRejection::Clock,
                                    ))
                                }
                                None => LifecycleError::Disallowed.into(),
                            })?;
                    self.tracker.capture(source.as_ref(), Some(floor))?.time()
                }
                _ => self.context.effective_time(),
            };
            if let Some(state) = &self.state_deadline
                && state.before.is_some_and(|before| now >= before)
            {
                state.rule.validate()?;
                return Err(orven_state::StateError::rejected(
                    &state.rule,
                    None,
                    orven_state::StateGuardRejection::Time,
                )
                .into());
            }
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
            .any(|(c, r, _)| c == collection && r == id)
        {
            if self.lifecycle_guards.len() >= self.limits().maximum_keys() {
                return Err(LifecycleError::Limit.into());
            }
            let bytes =
                std::mem::size_of::<(CollectionId, RecordId, Option<orven_core::Revision>)>()
                    .saturating_mul(2)
                    .saturating_add(collection.as_str().len())
                    .saturating_add(id.as_str().len());
            if self.tracked_bytes().saturating_add(bytes) > self.limits().maximum_bytes() {
                return Err(LifecycleError::Limit.into());
            }
            self.lifecycle_guards.try_reserve(1)?;
            self.read_bytes = self.read_bytes.saturating_add(bytes);
            self.lifecycle_guards
                .push((collection.clone(), id.clone(), None));
        }
        Ok(())
    }
    pub(crate) fn guard_dependency(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        revision: orven_core::Revision,
    ) -> Result<(), TransactionError> {
        self.guard_effective(collection, id)?;
        let entry = self
            .lifecycle_guards
            .iter_mut()
            .find(|(c, r, _)| c == collection && r == id)
            .ok_or(LifecycleError::Invalid)?;
        if entry.2.is_some_and(|old| old != revision) {
            return Err(LifecycleError::DependenciesInvalid.into());
        }
        entry.2 = Some(revision);
        Ok(())
    }
    pub(crate) fn validate_lifecycle_guards(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let guards = std::mem::take(&mut self.lifecycle_guards);
        for (collection, id, revision) in guards {
            if let Some(expected) = revision {
                let doc = self
                    .document(
                        &collection,
                        &id,
                        orven_document::ValueLimits::default(),
                        cancel,
                    )?
                    .ok_or(LifecycleError::DependenciesInvalid)?;
                if doc.revision() != expected {
                    return Err(LifecycleError::DependenciesInvalid.into());
                }
            }
            if !self
                .lifecycle_status(&collection, &id, cancel)?
                .is_some_and(orven_lifecycle::EffectiveValidity::is_active)
            {
                return Err(LifecycleError::ConditionFailed.into());
            }
            if let Some(meta) = self.record_lifecycle(&collection, &id, cancel)? {
                if self
                    .lifecycle_policy(&collection, cancel)?
                    .as_ref()
                    .map(|p| &p.reference)
                    != meta.policy.as_ref()
                {
                    return Err(LifecycleError::PolicyChanged.into());
                }
                self.guard_deadline(meta.effective_interval().end());
            }
        }
        self.lifecycle_commit.context = self.clock();
        self.lifecycle_commit.recheck()
    }
}
