use crate::{
    DocumentSnapshot, Transaction, TransactionError,
    dependency_storage::{dependency_root, dependency_scope, snapshot_dependency_keys},
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyError, DependencyEvent, DependencySequence, DependencyState, DependencyValue,
};
pub struct DependencyEventCursor {
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    after: Vec<u8>,
}
pub struct DependencyEventPage {
    pub events: Vec<DependencyEvent>,
    pub next: Option<DependencyEventCursor>,
}
fn event_key(sequence: u64, ordinal: u32) -> Vec<u8> {
    let mut key = sequence.to_be_bytes().to_vec();
    key.extend_from_slice(&ordinal.to_be_bytes());
    key
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn append_dependency_event(
        &mut self,
        before: Option<DependencyState>,
        after: Option<DependencyState>,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let record = after
            .as_ref()
            .or(before.as_ref())
            .ok_or(DependencyError::Invalid)?
            .record
            .clone();
        let (sequence, ordinal) = match self.dependency_event_sequence {
            Some((sequence, ordinal)) => (
                sequence,
                ordinal.checked_add(1).ok_or(DependencyError::Limit)?,
            ),
            None => {
                let previous = self
                    .read_bytes(&dependency_root("sequence")?, b"sequence", 1024, cancel)?
                    .map(|b| DependencySequence::decode(&b))
                    .transpose()?
                    .map_or(0, |s| s.value);
                let next = previous.checked_add(1).ok_or(DependencyError::Limit)?;
                self.stage_internal(
                    &dependency_root("sequence")?,
                    b"sequence",
                    Some(&DependencySequence { value: next }.encode()?),
                    cancel,
                )?;
                (next, 1)
            }
        };
        self.persist_lifecycle_clock(cancel)?;
        let event = DependencyEvent {
            record,
            origin_branch: self.identity().branch().id().as_str().into(),
            transaction: self.identity().id().as_str().into(),
            sequence,
            ordinal,
            at_micros: self.clock().effective_time().unix_micros(),
            clock_mode: self
                .branch_clock(cancel)?
                .map_or(orven_lifecycle::ClockMode::Authoritative, |c| c.mode()),
            before,
            after,
        };
        let key = event_key(sequence, ordinal);
        if self
            .read_bytes(&dependency_root("events")?, &key, 65536, cancel)?
            .is_some()
        {
            return Err(DependencyError::Conflict.into());
        }
        self.stage_internal(
            &dependency_root("events")?,
            &key,
            Some(&event.encode()?),
            cancel,
        )?;
        self.dependency_event_sequence = Some((sequence, ordinal));
        Ok(())
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn dependency_events(
        &self,
        cursor: Option<&DependencyEventCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyEventPage, TransactionError> {
        if maximum == 0 || maximum > 256 {
            return Err(DependencyError::Limit.into());
        }
        if cursor.is_some_and(|c| !c.root.same_version(self.root()) || &c.branch != self.branch()) {
            return Err(DependencyError::Scope.into());
        }
        let tree = dependency_root("events")?;
        let page = snapshot_dependency_keys(
            self.reader,
            self.root(),
            &tree,
            b"",
            cursor.map(|c| c.after.as_slice()),
            maximum,
            cancel,
        )?;
        let after = page.keys.last().cloned();
        let mut events = Vec::new();
        let mut bytes = 0usize;
        for key in page.keys {
            cancel.check()?;
            let data = crate::document_snapshot::snapshot_bytes(
                self.reader,
                self.root(),
                &tree,
                &key,
                65536,
                cancel,
            )?
            .ok_or(DependencyError::Encoding)?;
            bytes = bytes.saturating_add(data.len().saturating_mul(3));
            if bytes > 4_194_304 {
                return Err(DependencyError::Limit.into());
            }
            let event = DependencyEvent::decode_in_scope(&data, dependency_scope(self.branch())?)?;
            if event_key(event.sequence, event.ordinal) != key {
                return Err(DependencyError::Encoding.into());
            }
            events.push(event);
        }
        let next = if page.more {
            Some(DependencyEventCursor {
                root: self.root().clone(),
                branch: self.branch().clone(),
                after: after.ok_or(DependencyError::Encoding)?,
            })
        } else {
            None
        };
        Ok(DependencyEventPage { events, next })
    }
}
