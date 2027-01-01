use crate::{DocumentSnapshot, Transaction, TransactionError, lifecycle_storage::lifecycle_root};
use orven_core::{Revision, cancellation::CancellationToken, clock::Timestamp, page::PageReader};
use orven_lifecycle::{BranchClock, ClockMode, LifecycleValue};
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn branch_clock(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchClock>, TransactionError> {
        let record: Option<BranchClock> = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &lifecycle_root("clock")?,
            b"clock",
            65536,
            cancel,
        )?
        .map(|v| BranchClock::decode(&v).map_err(TransactionError::from))
        .transpose()?;
        if record
            .as_ref()
            .is_some_and(|c| c.mode() != ClockMode::Authoritative)
        {
            let entry = orven_branch::BranchCatalog::open(
                self.reader,
                self.pin.reference().catalog_root(),
                cancel,
            )?
            .lookup(
                self.branch().database(),
                orven_branch::BranchSelector::Id(self.branch()),
                cancel,
            )?
            .ok_or(orven_branch::BranchError::BranchMissing)?;
            if entry.metadata().kind() == orven_branch::BranchKind::Main {
                return Err(orven_lifecycle::LifecycleError::Denied.into());
            }
        }
        Ok(record)
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn branch_clock(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchClock>, TransactionError> {
        self.read_bytes(&lifecycle_root("clock")?, b"clock", 65536, cancel)?
            .map(|v| BranchClock::decode(&v).map_err(TransactionError::from))
            .transpose()
    }
    pub fn advance_branch_clock(
        mut self,
        target: Timestamp,
        expected: Revision,
        authorize: &mut dyn FnMut(&orven_branch::BranchIdentity) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, BranchClock), TransactionError> {
        if !authorize(self.identity().branch()) {
            return Err(TransactionError::ScopeMismatch);
        }
        let current = self
            .branch_clock(cancel)?
            .ok_or(orven_lifecycle::LifecycleError::Invalid)?;
        if current.revision() != expected {
            return Err(TransactionError::RevisionConflict {
                expected: Some(expected),
                observed: Some(current.revision()),
            });
        }
        if current.mode() != ClockMode::Simulated {
            return Err(orven_lifecycle::LifecycleError::Invalid.into());
        }
        if target < current.time() {
            return Err(orven_lifecycle::LifecycleError::ClockRollback.into());
        }
        let updated = BranchClock::new(
            ClockMode::Simulated,
            target,
            crate::catalog::catalog_revision()?,
        );
        self.stage_internal(
            &lifecycle_root("clock")?,
            b"clock",
            Some(&updated.encode()?),
            cancel,
        )?;
        self.clock = orven_core::clock::ClockContext::Simulated(target);
        Ok((self, updated))
    }
    pub fn configure_branch_clock(
        mut self,
        mode: ClockMode,
        at: Timestamp,
        expected: Option<Revision>,
        authorize: &mut dyn FnMut(&orven_branch::BranchIdentity) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, BranchClock), TransactionError> {
        if !authorize(self.identity().branch()) {
            return Err(TransactionError::ScopeMismatch);
        }
        let branch = orven_branch::BranchCatalog::open(self.reader(), self.catalog_root(), cancel)?
            .lookup(
                self.identity().branch().database(),
                orven_branch::BranchSelector::Id(self.identity().branch()),
                cancel,
            )?
            .ok_or(orven_branch::BranchError::BranchMissing)?;
        if branch.metadata().kind() == orven_branch::BranchKind::Main
            && mode != ClockMode::Authoritative
        {
            return Err(TransactionError::ScopeMismatch);
        }
        let current = self.branch_clock(cancel)?;
        if current.as_ref().map(BranchClock::revision) != expected {
            return Err(TransactionError::RevisionConflict {
                expected,
                observed: current.as_ref().map(BranchClock::revision),
            });
        }
        if current
            .as_ref()
            .is_some_and(|c| c.mode() != ClockMode::Authoritative)
            || mode == ClockMode::Authoritative && at != self.clock().effective_time()
        {
            return Err(orven_lifecycle::LifecycleError::Invalid.into());
        }
        let record = BranchClock::new(mode, at, crate::catalog::catalog_revision()?);
        self.stage_internal(
            &lifecycle_root("clock")?,
            b"clock",
            Some(&record.encode()?),
            cancel,
        )?;
        self.clock = match mode {
            ClockMode::Pinned => orven_core::clock::ClockContext::Pinned(at),
            ClockMode::Simulated => orven_core::clock::ClockContext::Simulated(at),
            ClockMode::Authoritative => self.clock,
        };
        Ok((self, record))
    }
}
