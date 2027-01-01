use crate::{DocumentSnapshot, StateOperation, StateRequirement, Transaction, TransactionError};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_dependency::DependencyRecord;
use orven_state::{
    StateError, StateGuardClause, StateGuardRejection, StateMachineBinding, StateTransitionId,
    StateValue,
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
impl StateGuardRequest {
    fn requirement(
        &self,
        branch: &orven_branch::BranchIdentity,
        binding: &StateMachineBinding,
        operation: StateOperation,
    ) -> StateRequirement {
        StateRequirement {
            operation,
            branch: branch.clone(),
            machine: binding.id.clone(),
            transition: Some(self.transition.clone()),
            binding: Some(binding.clone()),
            target: Some(self.record.clone()),
            record: Some(self.record.clone()),
            document_revision: Some(self.expected_document),
            state_revision: Some(self.expected_state),
            capability: None,
            dependency: None,
            indexed: None,
        }
    }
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
fn guard_error(
    request: &StateGuardRequest,
    clause: Option<usize>,
    error: TransactionError,
) -> TransactionError {
    let reason = match &error {
        TransactionError::State(error) => match error {
            StateError::Rejected(_) | StateError::Encoding => return error.clone().into(),
            StateError::Invalid => StateGuardRejection::Type,
            StateError::Scope => StateGuardRejection::Scope,
            StateError::Limit => StateGuardRejection::Budget,
            StateError::Conflict => StateGuardRejection::StaleEvidence,
            StateError::Missing => StateGuardRejection::Missing,
            StateError::Retired => StateGuardRejection::Retired,
            StateError::Terminal => StateGuardRejection::Terminal,
            StateError::Denied => StateGuardRejection::Actor,
            StateError::Guard => StateGuardRejection::Condition,
        },
        _ => return error,
    };
    StateError::rejected(&request.transition, clause, reason).into()
}
pub(crate) struct StateDeadline {
    pub rule: StateTransitionId,
    pub before: Option<orven_core::clock::Timestamp>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StateDependencyEvidence {
    edge: orven_dependency::DependencyEdge,
    revision: Revision,
}
pub(crate) struct StateGuardEvaluation {
    pub indexed: Vec<crate::DependencyPredicateObservation>,
    pub dependencies: Vec<StateDependencyEvidence>,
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
        if self
            .lifecycle_commit
            .state_deadline
            .as_ref()
            .is_none_or(|old| {
                old.before.is_none()
                    || end.is_some_and(|end| old.before.is_some_and(|before| end < before))
            })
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

    fn evaluate_state_dependency(
        &mut self,
        request: &StateGuardRequest,
        id: &orven_dependency::DependencyId,
        binding: &StateMachineBinding,
        authority: &dyn StateAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<StateDependencyEvidence, TransactionError> {
        let edge = self
            .dependency_edge(id, cancel)?
            .ok_or(StateError::Missing)?;
        if edge.definition.target.record != request.record {
            return Err(StateError::Scope.into());
        }
        let mut requirement = request.requirement(
            self.identity().branch(),
            binding,
            StateOperation::ReadDependency,
        );
        requirement.record = Some(edge.definition.source.record.clone());
        requirement.dependency = Some(id.clone());
        if !authority.authorize(&requirement) {
            return Err(StateError::Denied.into());
        }
        if !self.evaluate_dependency(id, cancel)?.is_satisfied() {
            return Err(StateError::Guard.into());
        }
        let source = edge.definition.source.record.reference()?;
        let observed = self
            .effective_document(source.collection(), source.record(), cancel)?
            .ok_or(StateError::Guard)?;
        let revision = observed.revision();
        if self
            .dependency_policy_version(id, edge.policy.version(), cancel)?
            .as_ref()
            != Some(&edge)
        {
            return Err(StateError::Conflict.into());
        }
        if let Some(end) = self.lifecycle_commit.deadline {
            self.guard_state_deadline(&request.transition, Some(end))?;
        }
        Ok(StateDependencyEvidence { edge, revision })
    }
    fn evaluate_state_indexed(
        &mut self,
        request: &StateGuardRequest,
        id: &orven_dependency::DependencyId,
        binding: &StateMachineBinding,
        authority: &dyn StateAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<crate::DependencyPredicateObservation, TransactionError> {
        let predicate = self
            .dependency_predicate(id, cancel)?
            .ok_or(StateError::Missing)?;
        if predicate.definition.target != request.record {
            return Err(StateError::Scope.into());
        }
        let mut requirement = request.requirement(
            self.identity().branch(),
            binding,
            StateOperation::ReadIndexed,
        );
        requirement.dependency = Some(id.clone());
        requirement.indexed = Some(predicate.definition.source.clone());
        if !authority.authorize(&requirement) {
            return Err(StateError::Denied.into());
        }
        if self
            .dependency_predicate_policy_version(id, predicate.policy.version(), cancel)?
            .as_ref()
            != Some(&predicate)
        {
            return Err(StateError::Conflict.into());
        }
        let mut observed = self.evaluate_dependency_predicate(&predicate, cancel)?;
        if !observed.is_satisfied() {
            return Err(StateError::Guard.into());
        }
        observed.examined = 0;
        Ok(observed)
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
        if !authority.authorize(&request.requirement(
            self.identity().branch(),
            &view.state.binding,
            StateOperation::CheckTransition,
        )) {
            return Err(StateError::Denied.into());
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
        self.validate_state_definition_types(&view.machine.definition, cancel)?;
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
        let mut dependencies = Vec::new();
        let mut indexed = Vec::new();
        for (index, clause) in rule.guard.all.iter().enumerate() {
            cancel.check()?;
            let pass = (|| -> Result<bool, TransactionError> {
                Ok(match clause {
                    StateGuardClause::Truth(value) => *value,
                    StateGuardClause::Capability(capability) => {
                        let mut requirement = request.requirement(
                            self.identity().branch(),
                            &view.state.binding,
                            StateOperation::RequireCapability,
                        );
                        requirement.capability = Some(capability.clone());
                        if !authority.authorize(&requirement) {
                            return Err(StateError::Denied.into());
                        }
                        true
                    }
                    StateGuardClause::Indexed(id) => {
                        indexed.push(self.evaluate_state_indexed(
                            request,
                            id,
                            &view.state.binding,
                            authority,
                            cancel,
                        )?);
                        true
                    }
                    StateGuardClause::DeclaredIndexed { minimum } => {
                        let predicates = self.dependency_predicates(cancel)?;
                        let ids: Vec<_> = predicates
                            .into_iter()
                            .filter(|p| p.definition.target == request.record)
                            .map(|p| p.definition.id)
                            .collect();
                        if ids.len() > 64 {
                            return Err(StateError::Limit.into());
                        }
                        if ids.len() < usize::from(*minimum) {
                            false
                        } else {
                            for id in ids {
                                indexed.push(self.evaluate_state_indexed(
                                    request,
                                    &id,
                                    &view.state.binding,
                                    authority,
                                    cancel,
                                )?);
                            }
                            true
                        }
                    }
                    StateGuardClause::Dependency(id) => {
                        dependencies.push(self.evaluate_state_dependency(
                            request,
                            id,
                            &view.state.binding,
                            authority,
                            cancel,
                        )?);
                        true
                    }
                    StateGuardClause::DeclaredDependencies { minimum } => {
                        let mut cursor = None;
                        let mut ids = Vec::new();
                        let mut examined = 0usize;
                        loop {
                            let page = self.dependency_sources(
                                &request.record,
                                cursor.as_ref(),
                                64,
                                cancel,
                            )?;
                            examined = examined.saturating_add(page.examined);
                            if examined > 64 {
                                return Err(StateError::Limit.into());
                            }
                            ids.extend(page.edges.into_iter().map(|e| e.definition.id));
                            cursor = page.next;
                            if cursor.is_none() {
                                break;
                            }
                        }
                        if ids.len() < usize::from(*minimum) {
                            false
                        } else {
                            for id in ids {
                                dependencies.push(self.evaluate_state_dependency(
                                    request,
                                    &id,
                                    &view.state.binding,
                                    authority,
                                    cancel,
                                )?);
                            }
                            true
                        }
                    }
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
                })
            })()
            .map_err(|error| guard_error(request, Some(index), error))?;
            if !pass {
                let reason = match clause {
                    StateGuardClause::Field(_) => StateGuardRejection::Field,
                    StateGuardClause::Time(_) => StateGuardRejection::Time,
                    StateGuardClause::Dependency(_)
                    | StateGuardClause::DeclaredDependencies { .. } => {
                        StateGuardRejection::Dependency
                    }
                    StateGuardClause::Indexed(_) | StateGuardClause::DeclaredIndexed { .. } => {
                        StateGuardRejection::Indexed
                    }
                    StateGuardClause::Capability(_) => StateGuardRejection::Actor,
                    StateGuardClause::Truth(_) => StateGuardRejection::Condition,
                };
                return Err(StateError::rejected(&request.transition, Some(index), reason).into());
            }
        }
        Ok(StateGuardEvaluation {
            binding: view.state.binding,
            indexed,
            dependencies,
        })
    }
    pub fn check_state_transition(
        &mut self,
        request: StateGuardRequest,
        authority: Arc<dyn StateAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<StateGuardEvidence, TransactionError> {
        let evaluation = self
            .evaluate_state_guard(&request, authority.as_ref(), cancel)
            .map_err(|e| guard_error(&request, None, e))?;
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
            let evaluated = self
                .evaluate_state_guard(&guard.request, guard.authority.as_ref(), cancel)
                .map_err(|e| guard_error(&guard.request, None, e))?;
            if evaluated.binding != guard.evaluation.binding
                || evaluated.dependencies != guard.evaluation.dependencies
                || evaluated.indexed != guard.evaluation.indexed
            {
                return Err(StateError::rejected(
                    &guard.request.transition,
                    None,
                    StateGuardRejection::StaleEvidence,
                )
                .into());
            }
        }
        Ok(())
    }
}
