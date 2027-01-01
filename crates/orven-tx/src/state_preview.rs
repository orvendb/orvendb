use crate::{StateAuthorizer, StateOperation, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{RecordState, StateError, StateMachineDefinition};
pub struct StateUpdateCursor {
    root: orven_storage::tree::TreeRoot,
    transaction: orven_core::identifier::TransactionId,
    definition: StateMachineDefinition,
    after: Vec<u8>,
}
pub struct StateUpdatePreview {
    pub records: Vec<RecordState>,
    pub next: Option<StateUpdateCursor>,
    pub inspected: usize,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn preview_state_machine_update(
        &mut self,
        definition: &StateMachineDefinition,
        cursor: Option<&StateUpdateCursor>,
        maximum: usize,
        authority: &dyn StateAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<StateUpdatePreview, TransactionError> {
        if !(1..=256).contains(&maximum) {
            return Err(StateError::Limit.into());
        }
        self.authorize_state(
            StateOperation::PreviewDefinition,
            &definition.id,
            None,
            &mut |r| authority.authorize(r),
        )?;
        self.validate_state_definition_types(definition, cancel)?;
        if cursor.is_some_and(|c| {
            !c.root.same_version(self.snapshot_root())
                || &c.transaction != self.identity().id()
                || &c.definition != definition
        }) {
            return Err(StateError::Scope.into());
        }
        let latest = self
            .latest_state_machine(&definition.id, cancel)?
            .ok_or(StateError::Missing)?;
        let mut prefix = definition.id.collection()?.as_str().as_bytes().to_vec();
        prefix.push(0);
        let page = self.dependency_keys(
            &crate::state_root("records")?,
            &prefix,
            cursor.map(|c| c.after.as_slice()),
            maximum,
            cancel,
        )?;
        let inspected = page.keys.len();
        let after = page.keys.last().cloned();
        let mut records = Vec::new();
        if latest.definition != *definition {
            for key in page.keys {
                cancel.check()?;
                let bytes = self
                    .read_bytes(&crate::state_root("records")?, &key, 65536, cancel)?
                    .ok_or(StateError::Encoding)?;
                let state = RecordState::decode_in_scope(
                    &bytes,
                    crate::dependency_scope(self.identity().branch())?,
                )?;
                if state.binding.id == definition.id && !state.deleted {
                    let reference = state.record.reference()?;
                    if self
                        .record_state(reference.collection(), reference.record(), cancel)?
                        .as_ref()
                        != Some(&state)
                    {
                        return Err(StateError::Encoding.into());
                    }
                    records.push(state);
                }
            }
        }
        let next = if page.more {
            Some(StateUpdateCursor {
                root: self.snapshot_root().clone(),
                transaction: self.identity().id().clone(),
                definition: definition.clone(),
                after: after.ok_or(StateError::Encoding)?,
            })
        } else {
            None
        };
        Ok(StateUpdatePreview {
            records,
            next,
            inspected,
        })
    }
}
