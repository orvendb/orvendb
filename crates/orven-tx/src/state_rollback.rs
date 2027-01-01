use crate::{StateAuthorizer, StateOperation, StateRequirement, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{StateError, StateMachineId, StateMachineVersion};
pub struct StateRollbackPlan {
    current: StateMachineVersion,
    restore: StateMachineVersion,
}
impl StateRollbackPlan {
    pub fn current(&self) -> &StateMachineVersion {
        &self.current
    }
    pub fn restore(&self) -> &StateMachineVersion {
        &self.restore
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn plan_state_machine_rollback(
        &mut self,
        id: &StateMachineId,
        retained_version: u64,
        authority: &dyn StateAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<StateRollbackPlan, TransactionError> {
        self.authorize_state(StateOperation::PreviewDefinition, id, None, &mut |r| {
            authority.authorize(r)
        })?;
        let current = self
            .latest_state_machine(id, cancel)?
            .ok_or(StateError::Missing)?;
        let restore = self
            .state_machine_version(id, retained_version, cancel)?
            .ok_or(StateError::Missing)?;
        if retained_version >= current.policy.version() {
            return Err(StateError::Invalid.into());
        }
        self.validate_state_definition_types(&restore.definition, cancel)?;
        Ok(StateRollbackPlan { current, restore })
    }
    pub fn apply_state_machine_rollback(
        self,
        plan: StateRollbackPlan,
        authorize: &mut dyn FnMut(&StateRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, StateMachineVersion), TransactionError> {
        let expected = plan.current.policy.revision();
        self.configure_state_machine(plan.restore.definition, Some(expected), authorize, cancel)
    }
}
