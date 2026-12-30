use std::num::NonZeroU64;

use orven_branch::RootRegistry;
use orven_core::cancellation::CancellationToken;
use orven_storage::{AppendAllocator, ControlFile, ControlStore, JournalId};

use crate::{
    Checkpoint, CheckpointPosition, TransactionError,
    journal::{Journal, JournalError, JournalIo},
};

pub struct CheckpointStore<'store> {
    pub(crate) controls: ControlStore<'store>,
    pub(crate) anchor: JournalId,
}
impl<'store> CheckpointStore<'store> {
    pub fn new(allocator: &AppendAllocator<'store>, anchor: JournalId) -> Self {
        Self {
            controls: allocator.control_store(),
            anchor,
        }
    }
    pub fn anchor(&self) -> JournalId {
        self.anchor
    }
    pub fn create<I: JournalIo>(
        &self,
        journal: &mut Journal<I>,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<Checkpoint, TransactionError> {
        for slot in 0..2 {
            if self
                .controls
                .read(
                    ControlFile::Checkpoint {
                        anchor: self.anchor,
                        slot,
                    },
                    4096,
                )?
                .is_some()
            {
                return Err(TransactionError::OutcomeAlreadyRecorded);
            }
        }
        let (checkpoint, _barrier) =
            self.capture(journal, registry, allocator, NonZeroU64::MIN, cancel)?;
        self.controls.write_new(
            ControlFile::Checkpoint {
                anchor: self.anchor,
                slot: 0,
            },
            &checkpoint.encode()?,
        )?;
        Ok(checkpoint)
    }
    pub(crate) fn capture<I: JournalIo>(
        &self,
        journal: &mut Journal<I>,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'_>,
        generation: NonZeroU64,
        cancel: &CancellationToken,
    ) -> Result<(Checkpoint, orven_branch::CatalogBarrier), TransactionError> {
        cancel.check()?;
        let barrier = registry.catalog_barrier(cancel)?;
        if self.controls.store_id() != barrier.root().store_id()
            || allocator.store_id() != barrier.root().store_id()
        {
            return Err(TransactionError::ScopeMismatch);
        }
        journal.io.check_context(barrier.root())?;
        let history = journal.history()?;
        if !history.catalog.same_version(barrier.root()) {
            return Err(orven_branch::BranchError::StaleCatalog.into());
        }
        allocator.sync_all().map_err(orven_core::Error::from)?;
        journal.sync()?;
        let snapshot = allocator.snapshot().map_err(orven_core::Error::from)?;
        let stream = journal.io.journal_id().ok_or(JournalError::Version)?;
        let checkpoint = Checkpoint::new(
            generation,
            self.anchor,
            stream,
            journal.header.clone(),
            CheckpointPosition {
                record_count: journal.records,
                offset: journal.durable,
                commit_sequence: history.last_commit,
            },
            barrier.root().clone(),
            snapshot,
        )?;
        Ok((checkpoint, barrier))
    }
}
