use crate::{DocumentSnapshot, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{StateAudit, StateError, StateEvent, StateValue};
pub struct StateEventCursor {
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    after: Vec<u8>,
}
pub struct StateEventPage {
    pub events: Vec<StateEvent>,
    pub next: Option<StateEventCursor>,
}
fn key(sequence: u64, ordinal: u32) -> Vec<u8> {
    let mut key = sequence.to_be_bytes().to_vec();
    key.extend_from_slice(&ordinal.to_be_bytes());
    key
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn append_state_event(
        &mut self,
        audit: &StateAudit,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let (sequence, ordinal) = match self.state_event_sequence {
            Some((sequence, ordinal)) => {
                (sequence, ordinal.checked_add(1).ok_or(StateError::Limit)?)
            }
            None => {
                let previous =
                    self.read_bytes(&crate::state_root("sequence")?, b"sequence", 8, cancel)?;
                let sequence = previous
                    .map(|b| {
                        b.try_into()
                            .map(u64::from_be_bytes)
                            .map_err(|_| StateError::Encoding)
                    })
                    .transpose()?
                    .unwrap_or(0)
                    .checked_add(1)
                    .ok_or(StateError::Limit)?;
                self.stage_internal(
                    &crate::state_root("sequence")?,
                    b"sequence",
                    Some(&sequence.to_be_bytes()),
                    cancel,
                )?;
                (sequence, 1)
            }
        };
        let event = StateEvent {
            audit: audit.clone(),
            sequence,
            ordinal,
        };
        let key = key(sequence, ordinal);
        if self
            .read_bytes(&crate::state_root("events")?, &key, 65536, cancel)?
            .is_some()
        {
            return Err(StateError::Conflict.into());
        }
        self.stage_internal(
            &crate::state_root("events")?,
            &key,
            Some(&event.encode()?),
            cancel,
        )?;
        self.state_event_sequence = Some((sequence, ordinal));
        Ok(())
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn state_events(
        &self,
        cursor: Option<&StateEventCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<StateEventPage, TransactionError> {
        if !(1..=256).contains(&maximum) {
            return Err(StateError::Limit.into());
        }
        if cursor.is_some_and(|c| !c.root.same_version(self.root()) || &c.branch != self.branch()) {
            return Err(StateError::Scope.into());
        }
        let root = crate::state_root("events")?;
        let page = crate::dependency_storage::snapshot_dependency_keys(
            self.reader,
            self.root(),
            &root,
            b"",
            cursor.map(|c| c.after.as_slice()),
            maximum,
            cancel,
        )?;
        let after = page.keys.last().cloned();
        let mut events = Vec::new();
        let mut bytes = 0usize;
        for entry in page.keys {
            cancel.check()?;
            let data = crate::document_snapshot::snapshot_bytes(
                self.reader,
                self.root(),
                &root,
                &entry,
                65536,
                cancel,
            )?
            .ok_or(StateError::Encoding)?;
            bytes = bytes.saturating_add(data.len().saturating_mul(3));
            if bytes > 4_194_304 {
                return Err(StateError::Limit.into());
            }
            let mut event = StateEvent::decode(&data)?;
            event.audit = StateAudit::decode_in_scope(
                &event.audit.encode()?,
                crate::dependency_scope(self.branch())?,
            )?;
            if key(event.sequence, event.ordinal) != entry
                || self
                    .state_audit(
                        &event.audit.after.record,
                        event.audit.after.revision,
                        cancel,
                    )?
                    .as_ref()
                    != Some(&event.audit)
            {
                return Err(StateError::Encoding.into());
            }
            events.push(event);
        }
        let next = if page.more {
            Some(StateEventCursor {
                root: self.root().clone(),
                branch: self.branch().clone(),
                after: after.ok_or(StateError::Encoding)?,
            })
        } else {
            None
        };
        Ok(StateEventPage { events, next })
    }
}
