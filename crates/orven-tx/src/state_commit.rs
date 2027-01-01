use crate::{
    StateAuthorizer, StateGuardRequest, StateOperation, StateRequirement, Transaction,
    TransactionError,
};
use orven_core::page::PageReader;
use orven_state::{StateError, StateGuardClause, StateValidityEffect};
use std::sync::Arc;
pub(crate) struct StateCommitAuthority {
    pub counters: Arc<crate::state_diagnostics::StateCounters>,
    pub authority: Arc<dyn StateAuthorizer>,
    pub actor: String,
    pub requirements: Vec<StateRequirement>,
}
impl StateCommitAuthority {
    pub(crate) fn recheck(&self) -> Result<(), TransactionError> {
        if self.authority.actor() != Some(self.actor.as_str())
            || self
                .requirements
                .iter()
                .any(|r| !self.authority.authorize(r))
        {
            crate::state_diagnostics::StateCounters::increment(&self.counters.commit_rejections, 1);
            return Err(StateError::Denied.into());
        }
        Ok(())
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn guard_state_authority(
        &mut self,
        check: StateCommitAuthority,
    ) -> Result<(), TransactionError> {
        let bytes = check
            .requirements
            .len()
            .saturating_mul(2048)
            .saturating_add(512);
        if self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes() {
            return Err(StateError::Limit.into());
        }
        self.read_bytes = self.read_bytes.saturating_add(bytes);
        self.lifecycle_commit.state_authorities.try_reserve(1)?;
        self.lifecycle_commit.state_authorities.push(check);
        Ok(())
    }
    pub(crate) fn guard_transition_authority(
        &mut self,
        request: &StateGuardRequest,
        before: &crate::StateRecordView,
        evaluation: &crate::state_guards::StateGuardEvaluation,
        authority: Arc<dyn StateAuthorizer>,
        actor: &str,
    ) -> Result<(), TransactionError> {
        let make = |op| request.requirement(self.identity().branch(), &before.state.binding, op);
        let mut requirements = vec![
            make(StateOperation::CheckTransition),
            make(StateOperation::ExecuteTransition),
        ];
        let rule = before
            .machine
            .definition
            .transition(&request.transition, &before.state.state)?;
        if rule.validity != StateValidityEffect::Preserve {
            let mut requirement = make(StateOperation::ApplyValidity);
            requirement.validity = Some(rule.validity);
            requirements.push(requirement);
        }
        for clause in &rule.guard.all {
            if let StateGuardClause::Capability(capability) = clause {
                let mut requirement = make(StateOperation::RequireCapability);
                requirement.capability = Some(capability.clone());
                requirements.push(requirement);
            }
        }
        for evidence in &evaluation.dependencies {
            let mut requirement = make(StateOperation::ReadDependency);
            requirement.record = Some(evidence.edge.definition.source.record.clone());
            requirement.dependency = Some(evidence.edge.definition.id.clone());
            requirements.push(requirement);
        }
        for evidence in &evaluation.indexed {
            let mut requirement = make(StateOperation::ReadIndexed);
            requirement.indexed = Some(evidence.predicate.definition.source.clone());
            requirement.dependency = Some(evidence.predicate.definition.id.clone());
            requirements.push(requirement);
        }
        self.guard_state_authority(StateCommitAuthority {
            counters: self.state_counters.clone(),
            authority,
            actor: actor.into(),
            requirements,
        })
    }
}
