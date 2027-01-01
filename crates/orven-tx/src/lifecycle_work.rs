use crate::{
    DeadlineEntry, DeadlineKind, DocumentSnapshot, Transaction, TransactionError,
    lifecycle_deadlines::{deadline, deadline_key},
    lifecycle_storage::lifecycle_root,
};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{
    LifecycleError, LifecycleValue, LifecycleWork, RecordLifecycle, WorkKind, WorkState,
};

#[derive(Clone)]
pub struct LifecycleWorkId {
    pub(crate) branch: orven_branch::BranchIdentity,
    pub(crate) key: Vec<u8>,
}
impl LifecycleWorkId {
    pub fn for_deadline(
        branch: &orven_branch::BranchIdentity,
        kind: DeadlineKind,
        entry: &DeadlineEntry,
    ) -> Self {
        Self {
            branch: branch.clone(),
            key: work_key(
                kind,
                &entry.collection,
                &entry.record,
                &entry.metadata,
                entry.due,
            ),
        }
    }
}
pub(crate) fn work_key(
    kind: DeadlineKind,
    collection: &CollectionId,
    id: &RecordId,
    meta: &RecordLifecycle,
    at: orven_core::clock::Timestamp,
) -> Vec<u8> {
    let mut key = deadline_key(at, collection, id);
    key.push(0);
    key.push(if kind == DeadlineKind::Activation {
        0
    } else {
        1
    });
    key.extend_from_slice(&meta.revision);
    key
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn ensure_lifecycle_schedule(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        expected: orven_core::Revision,
        authorize: &mut dyn FnMut(&crate::LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<Self, TransactionError> {
        self.authorize_lifecycle(
            crate::LifecycleOperation::Schedule,
            collection,
            Some(id),
            authorize,
        )?;
        let view = self.inspect_lifecycle(collection, id, cancel)?;
        if view.metadata.revision() != expected {
            return Err(LifecycleError::Conflict.into());
        }
        for kind in [DeadlineKind::Activation, DeadlineKind::Expiration] {
            self.index_lifecycle_deadline(kind, collection, id, None, &view.metadata, cancel)?;
        }
        self.schedule_lifecycle(collection, id, None, &view.metadata, cancel)?;
        self.persist_lifecycle_clock(cancel)?;
        Ok(self)
    }
    pub fn lifecycle_work(
        &mut self,
        id: &LifecycleWorkId,
        cancel: &CancellationToken,
    ) -> Result<Option<LifecycleWork>, TransactionError> {
        if &id.branch != self.identity().branch() {
            return Err(LifecycleError::Denied.into());
        }
        self.read_bytes(&lifecycle_root("work")?, &id.key, 65536, cancel)?
            .map(|v| LifecycleWork::decode(&v).map_err(TransactionError::from))
            .transpose()
    }
    pub(crate) fn save_lifecycle_work(
        &mut self,
        id: &LifecycleWorkId,
        work: &LifecycleWork,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if &id.branch != self.identity().branch() {
            return Err(LifecycleError::Denied.into());
        }
        self.stage_internal(
            &lifecycle_root("work")?,
            &id.key,
            Some(&work.encode()?),
            cancel,
        )
    }
    pub(crate) fn schedule_lifecycle(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        before: Option<&RecordLifecycle>,
        after: &RecordLifecycle,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        for kind in [DeadlineKind::Activation, DeadlineKind::Expiration] {
            if let Some((previous, at)) = before.and_then(|m| deadline(m, kind).map(|at| (m, at))) {
                let key = LifecycleWorkId {
                    branch: self.identity().branch().clone(),
                    key: work_key(kind, collection, id, previous, at),
                };
                if let Some(mut work) = self.lifecycle_work(&key, cancel)?
                    && matches!(work.state, WorkState::Pending | WorkState::Leased)
                {
                    work.state = WorkState::Superseded;
                    work.lease_owner = None;
                    work.lease_until = None;
                    self.save_lifecycle_work(&key, &work, cancel)?;
                }
            }
            if let Some(at) = deadline(after, kind) {
                let key = LifecycleWorkId {
                    branch: self.identity().branch().clone(),
                    key: work_key(kind, collection, id, after, at),
                };
                if let Some(existing) = self.lifecycle_work(&key, cancel)? {
                    if existing.collection != collection.as_str()
                        || existing.record != id.as_str()
                        || existing.lifecycle_revision != after.revision
                        || existing.due_micros != at.unix_micros()
                    {
                        return Err(LifecycleError::Encoding.into());
                    }
                    continue;
                }
                let work = LifecycleWork {
                    branch: self.identity().branch().id().as_str().into(),
                    collection: collection.as_str().into(),
                    record: id.as_str().into(),
                    kind: if kind == DeadlineKind::Activation {
                        WorkKind::Activate
                    } else {
                        WorkKind::Expire
                    },
                    due_micros: at.unix_micros(),
                    lifecycle_revision: after.revision,
                    state: WorkState::Pending,
                    attempts: 0,
                    lease_owner: None,
                    lease_until: None,
                    lease_revision: crate::catalog::catalog_revision()?.to_bytes(),
                    failure: None,
                };
                self.save_lifecycle_work(&key, &work, cancel)?;
            }
        }
        Ok(())
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_work(
        &self,
        id: &LifecycleWorkId,
        cancel: &CancellationToken,
    ) -> Result<Option<LifecycleWork>, TransactionError> {
        if &id.branch != self.branch() {
            return Err(LifecycleError::Denied.into());
        }
        crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &lifecycle_root("work")?,
            &id.key,
            65536,
            cancel,
        )?
        .map(|v| LifecycleWork::decode(&v).map_err(TransactionError::from))
        .transpose()
    }
}
