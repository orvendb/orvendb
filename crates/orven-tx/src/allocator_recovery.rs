use orven_branch::RootRegistry;
use orven_core::{Error, cancellation::CancellationToken, page::PageId};
use orven_storage::{AllocatorSnapshot, AppendAllocator, tree::TreeRoot};

use crate::{CommitSequence, TransactionError, ValidatedRecovery, journal::JournalError};

pub struct RecoveredState {
    pub(crate) validated: ValidatedRecovery,
}
impl ValidatedRecovery {
    pub fn reconstruct_allocator(
        self,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<RecoveredState, TransactionError> {
        cancel.check()?;
        if allocator.store_id() != self.plan.catalog.store_id() {
            return Err(TransactionError::ScopeMismatch);
        }
        if allocator.snapshot().map_err(Error::from)? != self.watermark {
            return Err(TransactionError::StaleHead);
        }
        if allocator.reusable_pages().map_err(Error::from)? != self.reusable {
            return Err(TransactionError::StaleHead);
        }
        if let Some(floor) = self.plan.allocator_floor
            && (floor.next_slot() > self.watermark.next_slot()
                || floor.last_generation() > self.watermark.last_generation())
        {
            return Err(JournalError::Corruption.into());
        }
        for page in self.pages.iter().chain(self.plan.allocations.iter()) {
            cancel.check()?;
            if page.slot >= self.watermark.next_slot()
                || page.generation > self.watermark.last_generation()
            {
                return Err(JournalError::Corruption.into());
            }
        }
        Ok(RecoveredState { validated: self })
    }
}
impl RecoveredState {
    pub fn catalog_root(&self) -> &TreeRoot {
        self.validated.catalog_root()
    }
    pub fn reachable_pages(&self) -> &[PageId] {
        &self.validated.pages
    }
    pub fn allocator_watermark(&self) -> AllocatorSnapshot {
        self.validated.watermark
    }
    pub fn reserved_slots(&self) -> u64 {
        self.validated
            .watermark
            .next_slot()
            .saturating_sub((self.validated.pages.len() + self.validated.reusable.len()) as u64)
    }
    pub fn last_commit_sequence(&self) -> Option<CommitSequence> {
        self.validated.plan.last_commit_sequence()
    }
    pub fn registry(
        &self,
        allocator: &AppendAllocator<'_>,
    ) -> Result<RootRegistry, TransactionError> {
        if allocator.store_id() != self.catalog_root().store_id() {
            return Err(TransactionError::ScopeMismatch);
        }
        if allocator.snapshot().map_err(Error::from)? != self.validated.watermark {
            return Err(TransactionError::StaleHead);
        }
        if allocator.reusable_pages().map_err(Error::from)? != self.validated.reusable {
            return Err(TransactionError::StaleHead);
        }
        Ok(self.validated.registry.clone())
    }
}
