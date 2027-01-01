use crate::{DocumentSnapshot, Transaction, TransactionError, state_storage::state_root};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{RecordState, StateError, StateValue};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn sync_state_document(
        &mut self,
        document: &orven_document::StoredDocument,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let identity = document.identity();
        if identity.store() != self.snapshot_root().store_id()
            || identity.database() != self.identity().branch().database()
        {
            return Err(StateError::Scope.into());
        }
        let collection = identity.collection();
        let id = identity.record();
        let metadata = self.record_state(collection, id, cancel)?;
        let mut state = match metadata {
            Some(meta) => {
                if meta.deleted && !document.is_deleted() {
                    return Err(StateError::Conflict.into());
                }
                meta
            }
            None => {
                if document.is_deleted() {
                    return Ok(());
                }
                let collection_meta = self.document_metadata(collection, cancel)?;
                if self
                    .read_stored_document(
                        &collection_meta,
                        id,
                        orven_document::ValueLimits::default(),
                        cancel,
                    )?
                    .is_some_and(|d| !d.is_deleted())
                {
                    return Ok(());
                }
                let Some(machine) = self.state_machine(collection, cancel)? else {
                    return Ok(());
                };
                RecordState {
                    record: crate::dependency_storage::dependency_record(
                        self.identity().branch(),
                        collection,
                        id,
                    )?,
                    binding: machine.binding(),
                    state: machine.definition.initial,
                    document: document.revision().to_bytes(),
                    revision: crate::catalog::catalog_revision()?.to_bytes(),
                    deleted: false,
                }
            }
        };
        state.document = document.revision().to_bytes();
        state.deleted = document.is_deleted();
        state.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.stage_internal(
            &state_root("records")?,
            &crate::lifecycle_storage::record_key(collection.as_str(), id.as_str().as_bytes()),
            Some(&state.encode()?),
            cancel,
        )
    }
    pub(crate) fn validate_state_records(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let root = state_root("records")?;
        let scope = crate::dependency_scope(self.identity().branch())?;
        let records = self
            .writes
            .iter()
            .filter(|w| w.root == root)
            .map(|w| {
                let bytes = w.after().ok_or(StateError::Invalid)?;
                RecordState::decode_in_scope(bytes, scope.clone())
            })
            .collect::<Result<Vec<_>, _>>()?;
        for record in records {
            cancel.check()?;
            let reference = record.record.reference()?;
            let actual = self
                .record_state(reference.collection(), reference.record(), cancel)?
                .ok_or(StateError::Encoding)?;
            if actual != record {
                return Err(StateError::Encoding.into());
            }
            let previous = DocumentSnapshot::new(self.reader, &self.pin)?.record_state(
                reference.collection(),
                reference.record(),
                cancel,
            )?;
            if let Some(previous) = previous {
                if previous.state != record.state || previous.binding != record.binding {
                    return Err(StateError::Conflict.into());
                }
            } else {
                let active = self
                    .state_machine(reference.collection(), cancel)?
                    .ok_or(StateError::Conflict)?;
                if active.binding() != record.binding || active.definition.initial != record.state {
                    return Err(StateError::Conflict.into());
                }
            }
        }
        Ok(())
    }
}
