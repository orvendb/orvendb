use orven_branch::{ReachabilityEpoch, RootPinKind};
use orven_core::{Error, cancellation::CancellationToken, page::PageId};
use orven_storage::{AllocatorSnapshot, AppendAllocator, ControlFile, ControlStore, JournalId};

use crate::{
    Checkpoint, CheckpointStore, RecoveryLimits, TransactionError,
    journal::{Journal, JournalError, JournalIo},
    recovery_roots::census,
};

pub struct ReachabilityMark<'a, 'store, I: JournalIo> {
    pub(crate) allocation_barrier: orven_storage::AllocationBarrier<'a, 'store>,
    pub(crate) epoch: &'a ReachabilityEpoch,
    pub(crate) allocator: &'a AppendAllocator<'store>,
    pub(crate) journal: &'a mut Journal<I>,
    pub(crate) controls: ControlStore<'store>,
    pub(crate) checkpoints: Vec<(ControlFile, Vec<u8>)>,
    pub(crate) stream: JournalId,
    pub(crate) watermark: AllocatorSnapshot,
    pub(crate) pages: Vec<PageId>,
    pub(crate) reads: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SweepReport {
    pub next_slot: u64,
    pub examined_slots: u64,
    pub reclaimed_pages: u64,
    pub complete: bool,
}
impl<I: JournalIo> ReachabilityMark<'_, '_, I> {
    pub fn sweep_retired(
        &mut self,
        start_slot: u64,
        maximum_slots: u64,
        cancel: &CancellationToken,
    ) -> Result<SweepReport, TransactionError> {
        self.verify(cancel)?;
        if maximum_slots == 0 || maximum_slots > 65_536 || start_slot > self.watermark.next_slot() {
            return Err(TransactionError::Limit);
        }
        let end = start_slot
            .saturating_add(maximum_slots)
            .min(self.watermark.next_slot());
        let mut reclaimed_pages = 0;
        for slot in start_slot..end {
            cancel.check()?;
            if !self.contains_slot(slot) {
                reclaimed_pages +=
                    u64::from(self.allocation_barrier.retire_unreachable(slot, cancel)?);
            }
        }
        self.verify(cancel)?;
        Ok(SweepReport {
            next_slot: end,
            examined_slots: end - start_slot,
            reclaimed_pages,
            complete: end == self.watermark.next_slot(),
        })
    }
    pub fn cleanup_aborted(
        &mut self,
        maximum_pages: usize,
        cancel: &CancellationToken,
    ) -> Result<usize, TransactionError> {
        self.verify(cancel)?;
        if maximum_pages == 0 || maximum_pages > 65_536 {
            return Err(TransactionError::Limit);
        }
        let history = self.journal.history()?;
        let mut candidates = Vec::new();
        let durable = self.journal.durable_offset();
        let marked = &self.pages;
        self.journal.inspect(|record| {
            if history
                .outcomes
                .get(&record.transaction)
                .is_some_and(|(_, outcome, end)| {
                    matches!(outcome, crate::TransactionOutcome::Aborted) && *end <= durable
                })
                && let crate::journal::JournalBody::Allocations { pages } = &record.body
            {
                for page in pages {
                    if candidates.len() < maximum_pages
                        && marked
                            .binary_search_by_key(&page.slot, |id| id.slot)
                            .is_err()
                    {
                        candidates.try_reserve(1)?;
                        candidates.push((record.transaction.clone(), *page));
                    }
                }
            }
            Ok(())
        })?;
        let mut reclaimed = 0;
        for (transaction, page) in candidates {
            self.verify(cancel)?;
            reclaimed += usize::from(self.allocation_barrier.retire_private(
                &transaction,
                page,
                cancel,
            )?);
        }
        Ok(reclaimed)
    }
    pub fn pages(&self) -> &[PageId] {
        &self.pages
    }
    pub fn page_reads(&self) -> u64 {
        self.reads
    }
    pub fn epoch_number(&self) -> u64 {
        self.epoch.number()
    }
    pub fn contains_slot(&self, slot: u64) -> bool {
        self.pages
            .binary_search_by_key(&slot, |page| page.slot)
            .is_ok()
    }
    pub fn verify(&self, cancel: &CancellationToken) -> Result<(), TransactionError> {
        cancel.check()?;
        if !self.epoch.is_current()?
            || self.allocator.snapshot().map_err(Error::from)? != self.watermark
            || self.journal.poisoned
        {
            return Err(TransactionError::StaleHead);
        }
        let (journals, controls) = self.controls.inventory()?;
        if journals.len() != 1 || journals.first() != Some(&self.stream) {
            return Err(TransactionError::ScopeMismatch);
        }
        let checkpoints: Vec<_> = controls
            .into_iter()
            .filter(|control| matches!(control, ControlFile::Checkpoint { .. }))
            .collect();
        if checkpoints.len() != self.checkpoints.len() {
            return Err(TransactionError::StaleHead);
        }
        for (control, expected) in &self.checkpoints {
            if !checkpoints.contains(control)
                || self.controls.read(*control, 4096)?.as_ref() != Some(expected)
            {
                return Err(TransactionError::StaleHead);
            }
        }
        Ok(())
    }
}
impl<I: JournalIo> Journal<I> {
    pub fn mark_reachable<'a, 'store>(
        &'a mut self,
        epoch: &'a ReachabilityEpoch,
        allocator: &'a AppendAllocator<'store>,
        checkpoints: &CheckpointStore<'store>,
        limits: RecoveryLimits,
        cancel: &CancellationToken,
    ) -> Result<ReachabilityMark<'a, 'store, I>, TransactionError> {
        if !epoch.is_current()? {
            return Err(TransactionError::StaleHead);
        }
        let controls = allocator.control_store();
        let (journals, files) = controls.inventory()?;
        let stream = self.io.journal_id().ok_or(JournalError::Version)?;
        if journals.len() != 1 || journals.first() != Some(&stream) {
            return Err(TransactionError::ScopeMismatch);
        }
        let mut retained = Vec::new();
        for control in files {
            if let ControlFile::Checkpoint { anchor, .. } = control {
                if anchor != checkpoints.anchor() {
                    return Err(TransactionError::ScopeMismatch);
                }
                let bytes = controls
                    .read(control, 4096)?
                    .ok_or(JournalError::Corruption)?;
                let checkpoint = Checkpoint::decode(&bytes)?;
                self.replay(Some(&checkpoint), cancel)?;
                retained.try_reserve(1)?;
                retained.push((control, bytes));
            }
        }
        if retained.is_empty() {
            return Err(JournalError::Corruption.into());
        }
        let plan = self.replay(None, cancel)?;
        if !plan.catalog.same_version(epoch.root()) {
            return Err(TransactionError::StaleHead);
        }
        let allocation_barrier = allocator.allocation_barrier().map_err(Error::from)?;
        let watermark = allocation_barrier.watermark();
        let mut catalogs = plan.retained;
        let mut data = Vec::new();
        for reference in epoch.references() {
            catalogs.try_reserve(1)?;
            catalogs.push(reference.catalog_root().clone());
            if reference.kind() != RootPinKind::Catalog {
                data.try_reserve(1)?;
                data.push(reference.root().clone());
            }
        }
        let marked = census(allocator, epoch.root(), &catalogs, &data, limits, cancel)?;
        let reusable = allocator.reusable_pages().map_err(Error::from)?;
        if marked.pages.iter().any(|page| {
            reusable
                .binary_search_by_key(&page.slot, |id| id.slot)
                .is_ok()
        }) {
            return Err(JournalError::Corruption.into());
        }
        let mark = ReachabilityMark {
            allocation_barrier,
            epoch,
            allocator,
            journal: self,
            controls,
            checkpoints: retained,
            stream,
            watermark,
            pages: marked.pages,
            reads: marked.reads,
        };
        mark.verify(cancel)?;
        Ok(mark)
    }
}
