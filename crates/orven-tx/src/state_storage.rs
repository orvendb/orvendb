use crate::{DocumentSnapshot, Transaction, TransactionError};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_state::{
    RecordState, StateError, StateMachineBinding, StateMachineId, StateMachineVersion, StateValue,
};
pub fn state_root(name: &str) -> Result<orven_catalog::RootKey, orven_catalog::CatalogError> {
    orven_catalog::RootKey::new(orven_catalog::RootKind::Internal, &format!("sm_{name}"))
}
pub(crate) fn machine_key(id: &StateMachineId) -> Result<Vec<u8>, StateError> {
    let mut key = id.collection()?.as_str().as_bytes().to_vec();
    key.push(0);
    key.extend_from_slice(id.name().as_bytes());
    Ok(key)
}
pub(crate) fn version_key(id: &StateMachineId, version: u64) -> Result<Vec<u8>, StateError> {
    if version == 0 {
        return Err(StateError::Invalid);
    }
    let mut key = machine_key(id)?;
    key.push(0);
    key.extend_from_slice(&version.to_be_bytes());
    Ok(key)
}
pub(crate) fn check_id(
    id: &StateMachineId,
    branch: &orven_branch::BranchIdentity,
) -> Result<(), TransactionError> {
    id.validate()?;
    if id.scope() != &crate::dependency_scope(branch)? {
        return Err(StateError::Scope.into());
    }
    Ok(())
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn state_machine_version(
        &mut self,
        id: &StateMachineId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<StateMachineVersion>, TransactionError> {
        check_id(id, self.identity().branch())?;
        let scope = crate::dependency_scope(self.identity().branch())?;
        let value = self
            .read_bytes(
                &state_root("versions")?,
                &version_key(id, version)?,
                65536,
                cancel,
            )?
            .map(|b| StateMachineVersion::decode_in_scope(&b, scope))
            .transpose()?;
        if value
            .as_ref()
            .is_some_and(|v| v.definition.id != *id || v.policy.version() != version)
        {
            return Err(StateError::Encoding.into());
        }
        Ok(value)
    }
    pub(crate) fn state_binding(
        &mut self,
        root: &str,
        key: &[u8],
        cancel: &CancellationToken,
    ) -> Result<Option<StateMachineBinding>, TransactionError> {
        let scope = crate::dependency_scope(self.identity().branch())?;
        self.read_bytes(&state_root(root)?, key, 65536, cancel)?
            .map(|b| {
                StateMachineBinding::decode_in_scope(&b, scope).map_err(TransactionError::from)
            })
            .transpose()
    }
    pub fn state_machine(
        &mut self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<StateMachineVersion>, TransactionError> {
        let Some(binding) = self.state_binding("active", collection.as_str().as_bytes(), cancel)?
        else {
            return Ok(None);
        };
        if binding.id.collection()? != *collection {
            return Err(StateError::Encoding.into());
        }
        let version = self
            .state_machine_version(&binding.id, binding.policy.version(), cancel)?
            .ok_or(StateError::Encoding)?;
        if version.binding() != binding {
            return Err(StateError::Encoding.into());
        }
        if self
            .state_machine_retirement(&binding.id, binding.policy.version(), cancel)?
            .is_some()
        {
            return Err(StateError::Retired.into());
        }
        Ok(Some(version))
    }
    pub fn record_state(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<RecordState>, TransactionError> {
        let scope = crate::dependency_scope(self.identity().branch())?;
        let key = crate::lifecycle_storage::record_key(collection.as_str(), id.as_str().as_bytes());
        let value = self
            .read_bytes(&state_root("records")?, &key, 65536, cancel)?
            .map(|b| RecordState::decode_in_scope(&b, scope))
            .transpose()?;
        if let Some(meta) = &value {
            if meta.record.collection() != collection.as_str()
                || meta.record.record() != id.as_str()
            {
                return Err(StateError::Encoding.into());
            }
            let definition = self
                .state_machine_version(&meta.binding.id, meta.binding.policy.version(), cancel)?
                .ok_or(StateError::Encoding)?;
            let collection_meta = self.document_metadata(collection, cancel)?;
            let document = self
                .read_stored_document(
                    &collection_meta,
                    id,
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
                .ok_or(StateError::Encoding)?;
            if definition.binding() != meta.binding
                || definition.definition.state(&meta.state).is_none()
                || document.revision().to_bytes() != meta.document
                || document.is_deleted() != meta.deleted
            {
                return Err(StateError::Encoding.into());
            }
        }
        Ok(value)
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn state_machine_version(
        &self,
        id: &StateMachineId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<StateMachineVersion>, TransactionError> {
        check_id(id, self.branch())?;
        let scope = crate::dependency_scope(self.branch())?;
        let value = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &state_root("versions")?,
            &version_key(id, version)?,
            65536,
            cancel,
        )?
        .map(|b| StateMachineVersion::decode_in_scope(&b, scope))
        .transpose()?;
        if value
            .as_ref()
            .is_some_and(|v| v.definition.id != *id || v.policy.version() != version)
        {
            return Err(StateError::Encoding.into());
        }
        Ok(value)
    }
    pub fn state_machine(
        &self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<StateMachineVersion>, TransactionError> {
        let scope = crate::dependency_scope(self.branch())?;
        let binding = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &state_root("active")?,
            collection.as_str().as_bytes(),
            65536,
            cancel,
        )?
        .map(|b| StateMachineBinding::decode_in_scope(&b, scope))
        .transpose()?;
        let Some(binding) = binding else {
            return Ok(None);
        };
        if binding.id.collection()? != *collection {
            return Err(StateError::Encoding.into());
        }
        let version = self
            .state_machine_version(&binding.id, binding.policy.version(), cancel)?
            .ok_or(StateError::Encoding)?;
        if version.binding() != binding {
            return Err(StateError::Encoding.into());
        }
        if self
            .state_machine_retirement(&binding.id, binding.policy.version(), cancel)?
            .is_some()
        {
            return Err(StateError::Retired.into());
        }
        Ok(Some(version))
    }
    pub fn record_state(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<RecordState>, TransactionError> {
        let scope = crate::dependency_scope(self.branch())?;
        let key = crate::lifecycle_storage::record_key(collection.as_str(), id.as_str().as_bytes());
        let value = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &state_root("records")?,
            &key,
            65536,
            cancel,
        )?
        .map(|b| RecordState::decode_in_scope(&b, scope))
        .transpose()?;
        if let Some(meta) = &value {
            if meta.record.collection() != collection.as_str()
                || meta.record.record() != id.as_str()
            {
                return Err(StateError::Encoding.into());
            }
            let definition = self
                .state_machine_version(&meta.binding.id, meta.binding.policy.version(), cancel)?
                .ok_or(StateError::Encoding)?;
            let document = self
                .record(
                    collection,
                    id,
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
                .ok_or(StateError::Encoding)?;
            if definition.binding() != meta.binding
                || definition.definition.state(&meta.state).is_none()
                || document.revision().to_bytes() != meta.document
                || document.is_deleted() != meta.deleted
            {
                return Err(StateError::Encoding.into());
            }
        }
        Ok(value)
    }
}
