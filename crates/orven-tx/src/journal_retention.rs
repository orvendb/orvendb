use std::num::NonZeroU64;

use orven_branch::RootRegistry;
use orven_core::{Error, cancellation::CancellationToken};
use orven_storage::{AppendAllocator, ControlFile, JournalFile, JournalId};

use crate::{
    Checkpoint, CheckpointPosition, CheckpointStore, RecoveryLimits, TransactionError,
    journal::{Journal, JournalError, JournalHeader},
};

#[derive(Clone, Copy, Debug)]
pub struct JournalRetention {
    pub forget_outcomes_through_sequence: u64,
}

pub struct JournalRollover<'store> {
    pub journal: Journal<JournalFile<'store>>,
    pub retired: JournalId,
    pub removed_bytes: u64,
}

impl<'store> CheckpointStore<'store> {
    pub fn rollover(
        &self,
        mut old: Journal<JournalFile<'store>>,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'store>,
        retention: JournalRetention,
        cancel: &CancellationToken,
    ) -> Result<JournalRollover<'store>, TransactionError> {
        cancel.check()?;
        let barrier = registry.catalog_barrier(cancel)?;
        let history = old.history()?;
        if !history.catalog.same_version(barrier.root())
            || history.last_commit > retention.forget_outcomes_through_sequence
            || history.seen.len() != history.outcomes.len()
        {
            return Err(TransactionError::StaleHead);
        }
        if allocator.store_id() != self.controls.store_id()
            || allocator.store_id() != barrier.root().store_id()
        {
            return Err(TransactionError::ScopeMismatch);
        }
        old.sync()?;
        old.replay(None, cancel)?
            .validate_roots(allocator, RecoveryLimits::default(), cancel)?
            .reconstruct_allocator(allocator, cancel)?;
        let previous = self.load()?;
        let checkpoint = previous.selected().ok_or(JournalError::Corruption)?;
        if checkpoint.journal() != old.io.id() {
            return Err(JournalError::Scope.into());
        }
        old.replay(Some(checkpoint), cancel)?;
        for control in self.controls.inventory()?.1 {
            if let ControlFile::Checkpoint { anchor, .. } = control
                && anchor != self.anchor
            {
                let bytes = self
                    .controls
                    .read(control, 4096)?
                    .ok_or(JournalError::Corruption)?;
                if Checkpoint::decode(&bytes)?.journal() == old.io.id() {
                    return Err(TransactionError::StaleHead);
                }
            }
        }
        let native = allocator.create_journal().map_err(Error::from)?;
        let header = JournalHeader::after_checkpoint(history.catalog.clone(), history.last_commit);
        let mut next = Journal::create(native, header.clone(), old.limits)?;
        next.metrics = old.metrics.clone();
        allocator.sync_all().map_err(Error::from)?;
        let snapshot = allocator.snapshot().map_err(Error::from)?;
        let generation = checkpoint.generation().get();
        for increment in 1..=2 {
            cancel.check()?;
            let generation = generation
                .checked_add(increment)
                .and_then(NonZeroU64::new)
                .ok_or(JournalError::Sequence)?;
            let replacement = Checkpoint::new(
                generation,
                self.anchor,
                next.io.id(),
                header.clone(),
                CheckpointPosition {
                    record_count: 0,
                    offset: next.durable,
                    commit_sequence: history.last_commit,
                },
                history.catalog.clone(),
                snapshot,
            )?;
            self.controls.replace(
                ControlFile::Checkpoint {
                    anchor: self.anchor,
                    slot: ((generation.get() - 1) % 2) as u8,
                },
                &replacement.encode()?,
            )?;
        }
        for slot in 0..2 {
            let bytes = self
                .controls
                .read(
                    ControlFile::Checkpoint {
                        anchor: self.anchor,
                        slot,
                    },
                    4096,
                )?
                .ok_or(JournalError::Corruption)?;
            let checkpoint = Checkpoint::decode(&bytes)?;
            if checkpoint.journal() != next.io.id() || checkpoint.journal_header() != &header {
                return Err(JournalError::Corruption.into());
            }
        }
        cancel.check()?;
        let retired = old.io.id();
        let removed_bytes = old.offset;
        old.io.remove_retired().map_err(Error::from)?;
        Ok(JournalRollover {
            journal: next,
            retired,
            removed_bytes,
        })
    }
}
