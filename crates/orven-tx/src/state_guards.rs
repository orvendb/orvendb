use crate::{DocumentSnapshot, StateOperation, StateRequirement, Transaction, TransactionError};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_dependency::DependencyRecord;
use orven_state::{
    StateError, StateGuardClause, StateMachineBinding, StateTransitionId, StateValue,
};
use std::sync::Arc;
pub trait StateAuthorizer: Send + Sync {
    fn authorize(&self, requirement: &StateRequirement) -> bool;
}
#[derive(Clone, Debug)]
pub struct StateGuardRequest {
    pub record: DependencyRecord,
    pub transition: StateTransitionId,
    pub expected_document: Revision,
    pub expected_state: Revision,
}
pub struct StateGuardEvidence {
    request: StateGuardRequest,
    binding: StateMachineBinding,
    transaction: orven_core::identifier::TransactionId,
}
impl StateGuardEvidence {
    pub fn request(&self) -> &StateGuardRequest {
        &self.request
    }
    pub fn binding(&self) -> &StateMachineBinding {
        &self.binding
    }
    pub fn transaction(&self) -> &orven_core::identifier::TransactionId {
        &self.transaction
    }
}
pub(crate) struct StateDeadline {
    pub rule: StateTransitionId,
    pub before: orven_core::clock::Timestamp,
}
pub(crate) struct StateGuardEvaluation {
    pub binding: StateMachineBinding,
}
pub(crate) struct StateGuardCheck {
    request: StateGuardRequest,
    evaluation: StateGuardEvaluation,
    authority: Arc<dyn StateAuthorizer>,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn guard_state_deadline(
        &mut self,
        rule: &StateTransitionId,
        end: Option<orven_core::clock::Timestamp>,
    ) -> Result<(), TransactionError> {
        self.guard_deadline(end);
        if let Some(end) = end
            && self
                .lifecycle_commit
                .state_deadline
                .as_ref()
                .is_none_or(|old| end < old.before)
        {
            if self.lifecycle_commit.state_deadline.is_none() {
                if self.tracked_bytes().saturating_add(4096) > self.limits.maximum_bytes() {
                    return Err(StateError::Limit.into());
                }
                self.read_bytes = self.read_bytes.saturating_add(4096);
            }
            self.lifecycle_commit.state_deadline = Some(StateDeadline {
                rule: rule.clone(),
                before: end,
            });
        }
        Ok(())
    }

    pub(crate) fn evaluate_state_guard(
        &mut self,
        request: &StateGuardRequest,
        authority: &dyn StateAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<StateGuardEvaluation, TransactionError> {
        cancel.check()?;
        if self.access() != crate::TransactionAccess::ReadWrite {
            return Err(TransactionError::ReadOnly);
        }
        request
            .record
            .validate_scope(&crate::dependency_scope(self.identity().branch())?)?;
        request.transition.validate()?;
        if request.transition.machine.scope() != request.record.scope()
            || request.transition.machine.collection()?.as_str() != request.record.collection()
        {
            return Err(StateError::Scope.into());
        }
        self.authorize_state(
            StateOperation::CheckTransition,
            &request.transition.machine,
            Some(&request.record),
            &mut |r| authority.authorize(r),
        )?;
        let reference = request.record.reference()?;
        let view = self
            .inspect_record_state(reference.collection(), reference.record(), cancel)?
            .ok_or(StateError::Missing)?;
        if view.document.revision() != request.expected_document
            || view.state.revision != request.expected_state.to_bytes()
            || view.state.binding.id != request.transition.machine
        {
            return Err(StateError::Conflict.into());
        }
        if view.state.deleted || view.state.state != request.transition.from {
            return Err(StateError::Guard.into());
        }
        if self
            .state_machine_retirement(
                &view.state.binding.id,
                view.state.binding.policy.version(),
                cancel,
            )?
            .is_some()
        {
            return Err(StateError::Retired.into());
        }
        let rule = view
            .machine
            .definition
            .transitions
            .iter()
            .find(|t| t.id == request.transition)
            .ok_or(StateError::Missing)?
            .clone();
        let source = view
            .machine
            .definition
            .state(&view.state.state)
            .ok_or(StateError::Encoding)?;
        if !source.permits_exit(rule.terminal_exit) {
            return Err(StateError::Terminal.into());
        }
        if self
            .effective_document(reference.collection(), reference.record(), cancel)?
            .is_none()
        {
            return Err(StateError::Guard.into());
        }
        let previous = DocumentSnapshot::new(self.reader, &self.pin)?.document(
            reference.collection(),
            reference.record(),
            orven_document::ValueLimits::default(),
            cancel,
        )?;
        let expected = previous.as_ref().and_then(|d| d.body()).map(|b| b.value());
        let staged = view.document.body().ok_or(StateError::Guard)?.value();
        for clause in &rule.guard.all {
            cancel.check()?;
            let pass = match clause {
                StateGuardClause::Truth(value) => *value,
                StateGuardClause::Time(guard) => {
                    let pass = guard.evaluate(self.clock())?;
                    if pass {
                        self.guard_state_deadline(
                            &request.transition,
                            guard
                                .before
                                .map(orven_core::clock::Timestamp::from_unix_micros),
                        )?;
                    }
                    pass
                }
                StateGuardClause::Field(guard) => guard.evaluate(expected, staged)?,
            };
            if !pass {
                return Err(StateError::Guard.into());
            }
        }
        Ok(StateGuardEvaluation {
            binding: view.state.binding,
        })
    }
    pub fn check_state_transition(
        &mut self,
        request: StateGuardRequest,
        authority: Arc<dyn StateAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<StateGuardEvidence, TransactionError> {
        let evaluation = self.evaluate_state_guard(&request, authority.as_ref(), cancel)?;
        if self.state_guards.len() >= 64
            || self.tracked_bytes().saturating_add(8192) > self.limits.maximum_bytes()
        {
            return Err(StateError::Limit.into());
        }
        self.state_guards.try_reserve(1)?;
        self.read_bytes = self.read_bytes.saturating_add(8192);
        let evidence = StateGuardEvidence {
            request: request.clone(),
            binding: evaluation.binding.clone(),
            transaction: self.identity().id().clone(),
        };
        self.state_guards.push(StateGuardCheck {
            request,
            evaluation,
            authority,
        });
        Ok(evidence)
    }
    pub(crate) fn validate_state_guards(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        for guard in std::mem::take(&mut self.state_guards) {
            let evaluated =
                self.evaluate_state_guard(&guard.request, guard.authority.as_ref(), cancel)?;
            if evaluated.binding != guard.evaluation.binding {
                return Err(StateError::Conflict.into());
            }
        }
        Ok(())
    }
}
