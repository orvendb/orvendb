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
pub struct CheckpointSelection {
    selected: Option<Checkpoint>,
    rejected: Vec<(u8, &'static str)>,
}
impl CheckpointSelection {
    pub fn selected(&self) -> Option<&Checkpoint> {
        self.selected.as_ref()
    }
    pub fn rejected_slots(&self) -> &[(u8, &'static str)] {
        &self.rejected
    }
}
impl<'store> CheckpointStore<'store> {
    pub fn load(&self) -> Result<CheckpointSelection, TransactionError> {
        let mut selected: Option<Checkpoint> = None;
        let mut rejected = Vec::new();
        rejected.try_reserve_exact(2)?;
        for slot in 0..2 {
            let Some(bytes) = self.controls.read(
                ControlFile::Checkpoint {
                    anchor: self.anchor,
                    slot,
                },
                4096,
            )?
            else {
                continue;
            };
            let value = match Checkpoint::decode(&bytes) {
                Ok(value) => value,
                Err(error) => {
                    rejected.push((slot, error.code()));
                    continue;
                }
            };
            if value.anchor() != self.anchor
                || value.catalog_root().store_id() != self.controls.store_id()
                || ((value.generation().get() - 1) % 2) as u8 != slot
            {
                rejected.push((slot, "checkpoint_scope"));
                continue;
            }
            if selected
                .as_ref()
                .is_none_or(|previous| value.generation() > previous.generation())
            {
                selected = Some(value);
            }
        }
        if selected.is_none() && !rejected.is_empty() {
            return Err(JournalError::Corruption.into());
        }
        Ok(CheckpointSelection { selected, rejected })
    }
    pub fn rotate<I: JournalIo>(
        &self,
        journal: &mut Journal<I>,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<Checkpoint, TransactionError> {
        let selection = self.load()?;
        let Some(previous) = selection.selected() else {
            return self.create(journal, registry, allocator, cancel);
        };
        let generation = previous
            .generation()
            .get()
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .ok_or(JournalError::Sequence)?;
        let (checkpoint, _barrier) =
            self.capture(journal, registry, allocator, generation, cancel)?;
        if self.load()?.selected().map(Checkpoint::generation) != Some(previous.generation()) {
            return Err(TransactionError::OutcomeAlreadyRecorded);
        }
        let slot = ((generation.get() - 1) % 2) as u8;
        self.controls.replace(
            ControlFile::Checkpoint {
                anchor: self.anchor,
                slot,
            },
            &checkpoint.encode()?,
        )?;
        Ok(checkpoint)
    }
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
        if self.load()?.selected().is_some() {
            return Err(TransactionError::OutcomeAlreadyRecorded);
        }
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
