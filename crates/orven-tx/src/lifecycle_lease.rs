use crate::{
    LifecycleOperation, LifecycleRequirement, LifecycleWorkId, Transaction, TransactionError,
};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{LifecycleError, LifecycleValue, WorkState};
#[derive(Clone)]
pub struct LifecycleLease {
    pub(crate) id: LifecycleWorkId,
    pub(crate) revision: [u8; 16],
    pub(crate) owner: String,
}
impl LifecycleLease {
    pub fn work_id(&self) -> &LifecycleWorkId {
        &self.id
    }
    pub fn revision(&self) -> Revision {
        Revision::from_bytes(self.revision)
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn claim_lifecycle_work(
        mut self,
        id: &LifecycleWorkId,
        owner: &str,
        lease_micros: u64,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, LifecycleLease), TransactionError> {
        if lease_micros == 0 || lease_micros > 60_000_000 {
            return Err(LifecycleError::Limit.into());
        }
        let mut work = self
            .lifecycle_work(id, cancel)?
            .ok_or(LifecycleError::Missing)?;
        self.authorize_lifecycle(
            LifecycleOperation::Schedule,
            &work
                .collection
                .parse()
                .map_err(|_| LifecycleError::Encoding)?,
            Some(&work.record.parse().map_err(|_| LifecycleError::Encoding)?),
            authorize,
        )?;
        let collection = work
            .collection
            .parse()
            .map_err(|_| LifecycleError::Encoding)?;
        let record = work.record.parse().map_err(|_| LifecycleError::Encoding)?;
        let metadata = self
            .record_lifecycle(&collection, &record, cancel)?
            .ok_or(LifecycleError::Missing)?;
        if metadata.revision != work.lifecycle_revision
            || self
                .lifecycle_policy(&collection, cancel)?
                .as_ref()
                .map(|p| &p.reference)
                != metadata.policy.as_ref()
        {
            return Err(LifecycleError::Conflict.into());
        }
        let now = self.clock().effective_time().unix_micros();
        if work.due_micros > now
            || !matches!(work.state, WorkState::Pending | WorkState::Leased)
            || work.state == WorkState::Leased && work.lease_until.is_some_and(|t| t > now)
        {
            return Err(LifecycleError::Conflict.into());
        }
        work.lease_until = Some(
            now.checked_add(i64::try_from(lease_micros).map_err(|_| LifecycleError::Limit)?)
                .ok_or(LifecycleError::Limit)?,
        );
        work.lease_owner = Some(owner.into());
        work.state = WorkState::Leased;
        work.branch = self.identity().branch().id().as_str().into();
        work.attempts = work.attempts.checked_add(1).ok_or(LifecycleError::Limit)?;
        work.lease_revision = crate::catalog::catalog_revision()?.to_bytes();
        work.failure = None;
        work.validate()?;
        let lease = LifecycleLease {
            id: id.clone(),
            revision: work.lease_revision,
            owner: owner.into(),
        };
        self.guard_deadline(
            work.lease_until
                .map(orven_core::clock::Timestamp::from_unix_micros),
        );
        self.persist_lifecycle_clock(cancel)?;
        self.save_lifecycle_work(id, &work, cancel)?;
        Ok((self, lease))
    }
    pub(crate) fn check_lifecycle_lease(
        &mut self,
        lease: &LifecycleLease,
        cancel: &CancellationToken,
    ) -> Result<orven_lifecycle::LifecycleWork, TransactionError> {
        let work = self
            .lifecycle_work(&lease.id, cancel)?
            .ok_or(LifecycleError::Missing)?;
        let persisted = crate::document_snapshot::snapshot_bytes(
            self.reader(),
            self.snapshot_root(),
            &crate::lifecycle_root("work")?,
            &lease.id.key,
            65536,
            cancel,
        )?
        .map(|v| orven_lifecycle::LifecycleWork::decode(&v))
        .transpose()?
        .ok_or(LifecycleError::Conflict)?;
        if work != persisted
            || work.state != WorkState::Leased
            || work.lease_revision != lease.revision
            || work.lease_owner.as_deref() != Some(lease.owner.as_str())
            || work
                .lease_until
                .is_none_or(|t| t <= self.clock().effective_time().unix_micros())
        {
            return Err(LifecycleError::Conflict.into());
        }
        Ok(work)
    }
    pub fn validate_lifecycle_lease(
        &mut self,
        lease: &LifecycleLease,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        self.check_lifecycle_lease(lease, cancel).map(|_| ())
    }
}
