use crate::{
    DocumentSnapshot, StateOperation, StateRequirement, Transaction, TransactionError,
    state_storage::{check_id, state_root, version_key},
};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_state::{StateError, StateMachineId, StateRetirement, StateValue};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn state_machine_retirement(
        &mut self,
        id: &StateMachineId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<StateRetirement>, TransactionError> {
        check_id(id, self.identity().branch())?;
        let scope = crate::dependency_scope(self.identity().branch())?;
        let value = self
            .read_bytes(
                &state_root("retired")?,
                &version_key(id, version)?,
                65536,
                cancel,
            )?
            .map(|b| StateRetirement::decode_in_scope(&b, scope))
            .transpose()?;
        if let Some(retired) = &value {
            let definition = self
                .state_machine_version(id, version, cancel)?
                .ok_or(StateError::Encoding)?;
            if retired.binding != definition.binding() {
                return Err(StateError::Encoding.into());
            }
        }
        Ok(value)
    }
    pub fn retire_state_machine(
        mut self,
        id: &StateMachineId,
        version: u64,
        expected: Revision,
        authorize: &mut dyn FnMut(&StateRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, StateRetirement), TransactionError> {
        self.authorize_state(StateOperation::Retire, id, None, authorize)?;
        let definition = self
            .state_machine_version(id, version, cancel)?
            .ok_or(StateError::Missing)?;
        if definition.policy.revision() != expected
            || self
                .state_machine_retirement(id, version, cancel)?
                .is_some()
        {
            return Err(StateError::Conflict.into());
        }
        let collection = id.collection()?;
        if self
            .state_machine(&collection, cancel)?
            .is_some_and(|v| v.binding() == definition.binding())
        {
            self.stage_internal(
                &state_root("active")?,
                collection.as_str().as_bytes(),
                None,
                cancel,
            )?;
        }
        let retired = StateRetirement {
            binding: definition.binding(),
            revision: crate::catalog::catalog_revision()?.to_bytes(),
        };
        self.stage_internal(
            &state_root("retired")?,
            &version_key(id, version)?,
            Some(&retired.encode()?),
            cancel,
        )?;
        Ok((self, retired))
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn state_machine_retirement(
        &self,
        id: &StateMachineId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<StateRetirement>, TransactionError> {
        check_id(id, self.branch())?;
        let scope = crate::dependency_scope(self.branch())?;
        let value = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &state_root("retired")?,
            &version_key(id, version)?,
            65536,
            cancel,
        )?
        .map(|b| StateRetirement::decode_in_scope(&b, scope))
        .transpose()?;
        if let Some(retired) = &value {
            let definition = self
                .state_machine_version(id, version, cancel)?
                .ok_or(StateError::Encoding)?;
            if retired.binding != definition.binding() {
                return Err(StateError::Encoding.into());
            }
        }
        Ok(value)
    }
}
