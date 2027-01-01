use crate::{
    DocumentSnapshot, Transaction, TransactionError,
    state_storage::{check_id, machine_key, state_root},
};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_state::{
    RecordState, StateError, StateMachineBinding, StateMachineId, StateMachineVersion,
};
#[derive(Clone)]
pub struct StateRecordView {
    pub state: RecordState,
    pub machine: StateMachineVersion,
    pub document: orven_document::StoredDocument,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn latest_state_machine(
        &mut self,
        id: &StateMachineId,
        cancel: &CancellationToken,
    ) -> Result<Option<StateMachineVersion>, TransactionError> {
        check_id(id, self.identity().branch())?;
        let Some(binding) = self.state_binding("latest", &machine_key(id)?, cancel)? else {
            return Ok(None);
        };
        let version = self
            .state_machine_version(id, binding.policy.version(), cancel)?
            .ok_or(StateError::Encoding)?;
        if version.binding() != binding {
            return Err(StateError::Encoding.into());
        }
        Ok(Some(version))
    }
    pub fn inspect_record_state(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<StateRecordView>, TransactionError> {
        let Some(state) = self.record_state(collection, id, cancel)? else {
            return Ok(None);
        };
        let machine = self
            .state_machine_version(&state.binding.id, state.binding.policy.version(), cancel)?
            .ok_or(StateError::Encoding)?;
        let collection = self.document_metadata(collection, cancel)?;
        let document = self
            .read_stored_document(
                &collection,
                id,
                orven_document::ValueLimits::default(),
                cancel,
            )?
            .ok_or(StateError::Encoding)?;
        Ok(Some(StateRecordView {
            state,
            machine,
            document,
        }))
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn latest_state_machine(
        &self,
        id: &StateMachineId,
        cancel: &CancellationToken,
    ) -> Result<Option<StateMachineVersion>, TransactionError> {
        check_id(id, self.branch())?;
        let scope = crate::dependency_scope(self.branch())?;
        let Some(binding) = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &state_root("latest")?,
            &machine_key(id)?,
            65536,
            cancel,
        )?
        .map(|b| StateMachineBinding::decode_in_scope(&b, scope))
        .transpose()?
        else {
            return Ok(None);
        };
        let version = self
            .state_machine_version(id, binding.policy.version(), cancel)?
            .ok_or(StateError::Encoding)?;
        if version.binding() != binding {
            return Err(StateError::Encoding.into());
        }
        Ok(Some(version))
    }
    pub fn inspect_record_state(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<StateRecordView>, TransactionError> {
        let Some(state) = self.record_state(collection, id, cancel)? else {
            return Ok(None);
        };
        let machine = self
            .state_machine_version(&state.binding.id, state.binding.policy.version(), cancel)?
            .ok_or(StateError::Encoding)?;
        let document = self
            .record(
                collection,
                id,
                orven_document::ValueLimits::default(),
                cancel,
            )?
            .ok_or(StateError::Encoding)?;
        Ok(Some(StateRecordView {
            state,
            machine,
            document,
        }))
    }
}
