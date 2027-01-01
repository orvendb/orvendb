use crate::{
    StateAuthorizer, StateGuardRequest, StateOperation, StateRecordView, Transaction,
    TransactionError,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{RecordState, StateError, StateGuardLimits, StateGuardRejection, StateValue};
use std::sync::Arc;
pub(crate) struct StateTransitionChange {
    pub write: crate::PendingDocumentWrite,
    pub actor: String,
    pub lifecycle_after: Option<orven_lifecycle::RecordLifecycle>,
    pub before: StateRecordView,
    pub after: RecordState,
    pub request: StateGuardRequest,
    pub authority: Arc<dyn StateAuthorizer>,
    pub evaluation: crate::state_guards::StateGuardEvaluation,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn simulate_state_transition(
        self,
        request: StateGuardRequest,
        authority: Arc<dyn StateAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordState), TransactionError> {
        if !matches!(self.clock(), orven_core::clock::ClockContext::Simulated(_)) {
            return Err(StateError::Denied.into());
        }
        self.execute_state_transition(request, authority, cancel)
    }
    pub fn pending_state_transition(
        &self,
        record: &orven_dependency::DependencyRecord,
    ) -> Option<&crate::PendingDocumentWrite> {
        self.state_transitions
            .iter()
            .find(|t| &t.after.record == record)
            .map(|t| &t.write)
    }
    pub fn execute_state_transition(
        self,
        request: StateGuardRequest,
        authority: Arc<dyn StateAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordState), TransactionError> {
        let counters = self.state_counters.clone();
        crate::state_diagnostics::StateCounters::increment(&counters.attempts, 1);
        let result = self.stage_state_transition_inner(request, authority, cancel);
        crate::state_diagnostics::StateCounters::increment(
            if result.is_err() {
                &counters.rejected
            } else {
                &counters.staged
            },
            1,
        );
        result
    }
    fn stage_state_transition_inner(
        mut self,
        request: StateGuardRequest,
        authority: Arc<dyn StateAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordState), TransactionError> {
        if matches!(self.clock(), orven_core::clock::ClockContext::Pinned(_)) {
            return Err(StateError::Denied.into());
        }
        if self.state_transitions.len() >= 32 {
            return Err(StateError::Limit.into());
        }
        if self
            .state_transitions
            .iter()
            .any(|t| t.request.record == request.record)
        {
            return Err(StateError::rejected(
                &request.transition,
                None,
                StateGuardRejection::StaleEvidence,
            )
            .into());
        }
        let actor = authority.actor().ok_or(StateError::Denied)?.to_owned();
        if actor.is_empty() || actor.len() > 128 || actor.chars().any(char::is_control) {
            return Err(StateError::Denied.into());
        }
        let reference = request.record.reference()?;
        let prior_guard = self
            .lifecycle_guards
            .iter()
            .any(|(c, r, _)| c == reference.collection() && r == reference.record());
        let evaluation = self.evaluate_state_guard(
            &request,
            authority.as_ref(),
            StateGuardLimits::default(),
            cancel,
        )?;
        let reference = request.record.reference()?;
        let before = self
            .inspect_record_state(reference.collection(), reference.record(), cancel)?
            .ok_or(StateError::Missing)?;
        if !authority.authorize(&request.requirement(
            self.identity().branch(),
            &before.state.binding,
            StateOperation::ExecuteTransition,
        )) {
            return Err(StateError::Denied.into());
        }
        let effect = before
            .machine
            .definition
            .transition(&request.transition, &before.state.state)?
            .validity;
        self.authorize_state_effect(&request, &before.state.binding, effect, authority.as_ref())?;
        if effect != orven_state::StateValidityEffect::Preserve && !prior_guard {
            self.lifecycle_guards
                .retain(|(c, r, _)| c != reference.collection() || r != reference.record());
        }
        let body = before.document.body().ok_or(StateError::Guard)?.clone();
        let bytes = body
            .footprint()
            .estimated_memory_bytes
            .saturating_add(evaluation.work.working_bytes)
            .saturating_add(16384);
        if self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes() {
            return Err(StateError::Limit.into());
        }
        self.read_bytes = self.read_bytes.saturating_add(bytes);
        let document = orven_document::StoredDocument::new(
            before.document.identity().clone(),
            crate::catalog::catalog_revision()?,
            before.document.schema(),
            body,
        );
        let write =
            self.stage_document(&document, orven_document::ValueLimits::default(), cancel)?;
        let mut after = self
            .record_state(reference.collection(), reference.record(), cancel)?
            .ok_or(StateError::Missing)?;
        after.state = request.transition.to.clone();
        after.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.stage_internal(
            &crate::state_root("records")?,
            &crate::lifecycle_storage::record_key(
                reference.collection().as_str(),
                reference.record().as_str().as_bytes(),
            ),
            Some(&after.encode()?),
            cancel,
        )?;
        self.apply_state_effect(&request, effect, cancel)?;
        let lifecycle_after =
            self.record_lifecycle(reference.collection(), reference.record(), cancel)?;
        self.append_state_audit(
            &orven_state::StateAudit {
                simulated: matches!(self.clock(), orven_core::clock::ClockContext::Simulated(_)),
                before: before.state.clone(),
                after: after.clone(),
                rule: Some(request.transition.clone()),
                actor: actor.clone(),
                transaction: self.identity().id().as_str().into(),
                origin_branch: self.identity().branch().id().as_str().into(),
                at_micros: self.clock().effective_time().unix_micros(),
            },
            cancel,
        )?;
        self.guard_transition_authority(&request, &before, &evaluation, authority.clone(), &actor)?;
        self.state_transitions.try_reserve(1)?;
        self.state_transitions.push(StateTransitionChange {
            write,
            actor,
            lifecycle_after,
            before,
            after: after.clone(),
            request,
            authority,
            evaluation,
        });
        Ok((self, after))
    }
    pub(crate) fn validate_state_transition_fences(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let fences: Vec<_> = self
            .state_transitions
            .iter()
            .map(|t| (t.request.clone(), t.after.clone()))
            .collect();
        for (request, after) in fences {
            cancel.check()?;
            let reference = request.record.reference()?;
            if self
                .record_state(reference.collection(), reference.record(), cancel)?
                .as_ref()
                != Some(&after)
            {
                return Err(StateError::rejected(
                    &request.transition,
                    None,
                    StateGuardRejection::StaleEvidence,
                )
                .into());
            }
        }
        Ok(())
    }
    pub(crate) fn validate_state_transitions(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let transitions = std::mem::take(&mut self.state_transitions);
        for transition in &transitions {
            cancel.check()?;
            if transition.authority.actor() != Some(transition.actor.as_str()) {
                return Err(StateError::Denied.into());
            }
            let reference = transition.request.record.reference()?;
            let actual = self
                .inspect_record_state(reference.collection(), reference.record(), cancel)?
                .ok_or(StateError::Missing)?;
            if actual.state != transition.after
                || actual.document.body() != transition.before.document.body()
            {
                return Err(StateError::Conflict.into());
            }
            if !transition
                .authority
                .authorize(&transition.request.requirement(
                    self.identity().branch(),
                    &transition.before.state.binding,
                    StateOperation::ExecuteTransition,
                ))
            {
                return Err(StateError::Denied.into());
            }
            let effect = transition
                .before
                .machine
                .definition
                .transition(
                    &transition.request.transition,
                    &transition.before.state.state,
                )?
                .validity;
            self.authorize_state_effect(
                &transition.request,
                &transition.before.state.binding,
                effect,
                transition.authority.as_ref(),
            )?;
            if self.record_lifecycle(reference.collection(), reference.record(), cancel)?
                != transition.lifecycle_after
            {
                return Err(StateError::Conflict.into());
            }
            let evaluated = self.evaluate_state_guard_subject(
                &transition.request,
                transition.authority.as_ref(),
                StateGuardLimits::default(),
                Some(&transition.before),
                cancel,
            )?;
            if evaluated.binding != transition.evaluation.binding
                || evaluated.dependencies != transition.evaluation.dependencies
                || evaluated.indexed != transition.evaluation.indexed
            {
                return Err(StateError::rejected(
                    &transition.request.transition,
                    None,
                    StateGuardRejection::StaleEvidence,
                )
                .into());
            }
        }
        self.state_transitions = transitions;
        Ok(())
    }
}
