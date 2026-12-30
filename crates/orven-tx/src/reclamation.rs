use orven_branch::{ReachabilityEpoch, RootPinKind};
use orven_core::{Error, cancellation::CancellationToken, page::PageId};
use orven_storage::{AllocatorSnapshot, AppendAllocator, ControlFile, ControlStore, JournalId};

use crate::{
    Checkpoint, CheckpointStore, ReclamationBudget, RecoveryLimits, TransactionError,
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
    pub written_bytes: u64,
    pub complete: bool,
}
impl<I: JournalIo> ReachabilityMark<'_, '_, I> {
    pub fn sweep_retired(
        &mut self,
        start_slot: u64,
        maximum_slots: u64,
        cancel: &CancellationToken,
    ) -> Result<SweepReport, TransactionError> {
        self.sweep_budgeted(
            start_slot,
            ReclamationBudget {
                maximum_scan_slots: maximum_slots,
                ..ReclamationBudget::default()
            },
            cancel,
        )
    }
    pub fn sweep_budgeted(
        &mut self,
        start_slot: u64,
        budget: ReclamationBudget,
        cancel: &CancellationToken,
    ) -> Result<SweepReport, TransactionError> {
        budget.validate()?;
        self.verify(cancel)?;
        if self.pages.len() > budget.maximum_marked_pages
            || self.journal.records > budget.maximum_journal_records
        {
            return Err(TransactionError::Limit);
        }
        let maximum_slots = budget.maximum_scan_slots;
        if maximum_slots == 0 || maximum_slots > 65_536 || start_slot > self.watermark.next_slot() {
            return Err(TransactionError::Limit);
        }
        let end = start_slot
            .saturating_add(maximum_slots)
            .min(self.watermark.next_slot());
        let mut reclaimed_pages = 0;
        let mut written_bytes = 0u64;
        let mut next_slot = start_slot;
        for slot in start_slot..end {
            cancel.check()?;
            if reclaimed_pages >= budget.maximum_reclaimed_pages {
                break;
            }
            if !self.contains_slot(slot) {
                let required = self
                    .allocator
                    .retirement_write_bytes()
                    .map_err(Error::from)?;
                if written_bytes.saturating_add(required) > budget.maximum_write_bytes {
                    break;
                }
                if self.allocation_barrier.retire_unreachable(slot, cancel)? {
                    self.journal
                        .metrics
                        .reclaimed(self.epoch.root().page_size().bytes());
                    reclaimed_pages += 1;
                    written_bytes += required;
                }
            }
            next_slot = slot + 1;
        }
        self.verify(cancel)?;
        Ok(SweepReport {
            next_slot,
            examined_slots: next_slot - start_slot,
            reclaimed_pages,
            written_bytes,
            complete: next_slot == self.watermark.next_slot(),
        })
    }
    pub fn cleanup_aborted(
        &mut self,
        maximum_pages: usize,
        cancel: &CancellationToken,
    ) -> Result<usize, TransactionError> {
        self.cleanup_aborted_budgeted(
            ReclamationBudget {
                maximum_reclaimed_pages: maximum_pages as u64,
                ..ReclamationBudget::default()
            },
            cancel,
        )
    }
    pub fn cleanup_aborted_budgeted(
        &mut self,
        budget: ReclamationBudget,
        cancel: &CancellationToken,
    ) -> Result<usize, TransactionError> {
        budget.validate()?;
        self.verify(cancel)?;
        if self.pages.len() > budget.maximum_marked_pages
            || self.journal.records > budget.maximum_journal_records
        {
            return Err(TransactionError::Limit);
        }
        let maximum_pages = budget.maximum_reclaimed_pages as usize;
        if maximum_pages == 0 || maximum_pages > 65_536 {
            return Err(TransactionError::Limit);
        }
        let history = self.journal.history()?;
        let durable = self.journal.durable_offset();
        let marked = &self.pages;
        let mut reusable = self.allocator.reusable_pages().map_err(Error::from)?;
        let barrier = &self.allocation_barrier;
        let allocator = self.allocator;
        let metrics = self.journal.metrics();
        let page_bytes = self.epoch.root().page_size().bytes();
        let mut reclaimed = 0;
        let mut written = 0u64;
        self.journal.inspect(|record| {
            cancel.check().map_err(JournalError::from)?;
            if history
                .outcomes
                .get(&record.transaction)
                .is_some_and(|(_, outcome, end)| {
                    matches!(outcome, crate::TransactionOutcome::Aborted) && *end <= durable
                })
                && let crate::journal::JournalBody::Allocations { pages } = &record.body
            {
                for page in pages {
                    if reclaimed >= maximum_pages {
                        break;
                    }
                    if marked
                        .binary_search_by_key(&page.slot, |id| id.slot)
                        .is_ok()
                    {
                        continue;
                    }
                    let position = match reusable.binary_search_by_key(&page.slot, |id| id.slot) {
                        Ok(_) => continue,
                        Err(position) => position,
                    };
                    let required = allocator
                        .retirement_write_bytes()
                        .map_err(Error::from)
                        .map_err(JournalError::from)?;
                    if written.saturating_add(required) > budget.maximum_write_bytes {
                        break;
                    }
                    reusable.try_reserve(1)?;
                    if barrier
                        .retire_private(&record.transaction, *page, cancel)
                        .map_err(JournalError::from)?
                    {
                        reusable.insert(position, *page);
                        metrics.reclaimed(page_bytes);
                        reclaimed += 1;
                        written += required;
                    }
                }
            }
            Ok(())
        })?;
        self.verify(cancel)?;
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
    pub fn mark_with_budget<'a, 'store>(
        &'a mut self,
        epoch: &'a ReachabilityEpoch,
        allocator: &'a AppendAllocator<'store>,
        checkpoints: &CheckpointStore<'store>,
        budget: ReclamationBudget,
        cancel: &CancellationToken,
    ) -> Result<ReachabilityMark<'a, 'store, I>, TransactionError> {
        let limits = budget.validate()?;
        if self.records > budget.maximum_journal_records {
            return Err(TransactionError::Limit);
        }
        self.mark_reachable(epoch, allocator, checkpoints, limits, cancel)
    }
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
        retained.sort_unstable_by_key(|(control, _)| match control {
            ControlFile::Checkpoint { slot, .. } => *slot,
            _ => 2,
        });
        let plan = self.replay(None, cancel)?;
        if !plan.catalog.same_version(epoch.root()) {
            return Err(TransactionError::StaleHead);
        }
        let allocation_barrier = allocator.allocation_barrier().map_err(Error::from)?;
        let watermark = allocation_barrier.watermark();
        if plan.allocations.iter().any(|page| {
            page.slot >= watermark.next_slot() || page.generation > watermark.last_generation()
        }) {
            return Err(JournalError::Corruption.into());
        }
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
