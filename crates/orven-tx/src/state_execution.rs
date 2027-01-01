use crate::{
    StateAuthorizer, StateGuardRequest, StateOperation, StateRecordView, Transaction,
    TransactionError,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{RecordState, StateError, StateGuardLimits, StateGuardRejection, StateValue};
use std::sync::Arc;
pub(crate) struct StateTransitionChange {
    pub before: StateRecordView,
    pub after: RecordState,
    pub request: StateGuardRequest,
    pub authority: Arc<dyn StateAuthorizer>,
    pub evaluation: crate::state_guards::StateGuardEvaluation,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn execute_state_transition(
        mut self,
        request: StateGuardRequest,
        authority: Arc<dyn StateAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordState), TransactionError> {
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
        self.state_transitions.try_reserve(1)?;
        self.state_transitions.push(StateTransitionChange {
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
