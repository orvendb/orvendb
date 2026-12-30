use std::collections::HashSet;

use orven_core::{cancellation::CancellationToken, page::PageId};
use orven_storage::tree::TreeRoot;

use crate::{
    Checkpoint, CommitSequence, TransactionError, TransactionOutcome,
    journal::{Journal, JournalBody, JournalError, JournalIo},
};

pub struct ReplayPlan {
    pub(crate) catalog: TreeRoot,
    pub(crate) retained: Vec<TreeRoot>,
    pub(crate) allocations: Vec<PageId>,
    pub(crate) sequence: Option<CommitSequence>,
    pub(crate) records: u64,
    pub(crate) bytes: u64,
    pub(crate) checkpoint: Option<std::num::NonZeroU64>,
    pub(crate) allocator_floor: Option<orven_storage::AllocatorSnapshot>,
}
impl ReplayPlan {
    pub fn catalog_root(&self) -> &TreeRoot {
        &self.catalog
    }
    pub fn retained_catalogs(&self) -> &[TreeRoot] {
        &self.retained
    }
    pub fn allocation_records(&self) -> &[PageId] {
        &self.allocations
    }
    pub fn last_commit_sequence(&self) -> Option<CommitSequence> {
        self.sequence
    }
    pub fn examined_records(&self) -> u64 {
        self.records
    }
    pub fn examined_bytes(&self) -> u64 {
        self.bytes
    }
    pub fn checkpoint_generation(&self) -> Option<std::num::NonZeroU64> {
        self.checkpoint
    }
}
impl<I: JournalIo> Journal<I> {
    pub fn replay(
        &mut self,
        checkpoint: Option<&Checkpoint>,
        cancel: &CancellationToken,
    ) -> Result<ReplayPlan, TransactionError> {
        cancel.check()?;
        if self.poisoned {
            return Err(JournalError::Poisoned.into());
        }
        let history = self.history()?;
        let mut retained = Vec::new();
        retained.try_reserve(1)?;
        retained.push(self.header.base_catalog().clone());
        let mut seen = HashSet::new();
        seen.try_reserve(history.outcomes.len() + 1)?;
        seen.insert(self.header.base_catalog().local().encode()?);
        let mut at_checkpoint = self.header.base_catalog().clone();
        let mut checkpoint_sequence = self.header.base_commit_sequence();
        for (_, outcome, end) in history.outcomes.values() {
            cancel.check()?;
            if let TransactionOutcome::Committed(outcome) = outcome {
                if retained.len() >= 65536 {
                    return Err(TransactionError::Limit);
                }
                let root = outcome.catalog_root();
                if seen.insert(root.local().encode()?) {
                    retained.try_reserve(1)?;
                    retained.push(root.clone());
                }
                if checkpoint.is_some_and(|checkpoint| *end <= checkpoint.position().offset)
                    && outcome.commit_sequence().get() > checkpoint_sequence
                {
                    checkpoint_sequence = outcome.commit_sequence().get();
                    at_checkpoint = root.clone();
                }
            }
        }
        let mut boundary = checkpoint.is_none_or(|checkpoint| {
            checkpoint.position().record_count == 0
                && checkpoint.position().offset == self.header_end
        });
        let mut allocations = Vec::new();
        self.inspect_positions(|record, position| {
            cancel.check().map_err(JournalError::from)?;
            if checkpoint.is_some_and(|checkpoint| {
                record.sequence.get() == checkpoint.position().record_count
                    && position.end == checkpoint.position().offset
            }) {
                boundary = true;
            }
            if let JournalBody::Allocations { pages } = &record.body {
                if allocations.len() + pages.len() > 1_048_576 {
                    return Err(JournalError::Limit);
                }
                allocations.try_reserve(pages.len())?;
                allocations.extend_from_slice(pages);
            }
            Ok(())
        })?;
        if let Some(checkpoint) = checkpoint
            && (self
                .io
                .journal_id()
                .is_some_and(|id| id != checkpoint.journal())
                || checkpoint.journal_header() != &self.header
                || checkpoint.position().offset > self.durable
                || !boundary
                || checkpoint.position().commit_sequence != checkpoint_sequence
                || !checkpoint.catalog_root().same_version(&at_checkpoint))
        {
            return Err(JournalError::Corruption.into());
        }
        Ok(ReplayPlan {
            catalog: history.catalog,
            retained,
            allocations,
            sequence: if history.last_commit == 0 {
                None
            } else {
                Some(CommitSequence::try_from(history.last_commit)?)
            },
            records: self.records,
            bytes: self.offset,
            checkpoint: checkpoint.map(Checkpoint::generation),
            allocator_floor: checkpoint.map(Checkpoint::allocator),
        })
    }
}
