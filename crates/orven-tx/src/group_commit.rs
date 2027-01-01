use std::{collections::HashSet, num::NonZeroU64};

use orven_branch::{BranchCatalog, BranchHead, HeadVersion, PreparedCatalog, RootRegistry};
use orven_core::{
    cancellation::CancellationToken,
    clock::ClockContext,
    durability::{CommitEvidence, DurabilityMode},
    page::PageId,
};
use orven_storage::{
    AppendAllocator,
    tree::{AllocatorTreePages, EditLimits, TreeReader, TreeRoot},
};

use crate::{
    CommitCoordinator, CommitReceipt, CommitSequence, PreparedTransaction, TransactionError,
    TransactionIdentity,
    commit::CommitResources,
    journal::{
        Journal, JournalBody, JournalError, JournalIo, JournalRecord, MAX_ALLOCATION_RECORD_PAGES,
    },
};

#[derive(Clone, Copy, Debug)]
pub struct GroupCommitLimits {
    transactions: usize,
    pages: usize,
    journal_bytes: usize,
}
impl GroupCommitLimits {
    pub fn new(
        maximum_transactions: usize,
        maximum_pages: usize,
        maximum_journal_bytes: usize,
    ) -> Result<Self, TransactionError> {
        if !(1..=64).contains(&maximum_transactions)
            || !(1..=65536).contains(&maximum_pages)
            || !(1024..=16_777_216).contains(&maximum_journal_bytes)
        {
            return Err(TransactionError::Limit);
        }
        Ok(Self {
            transactions: maximum_transactions,
            pages: maximum_pages,
            journal_bytes: maximum_journal_bytes,
        })
    }
}
impl Default for GroupCommitLimits {
    fn default() -> Self {
        Self {
            transactions: 32,
            pages: 65536,
            journal_bytes: 8_388_608,
        }
    }
}

pub struct GroupCommitReceipt {
    journal_flushes: u64,
    receipts: Vec<CommitReceipt>,
    catalog: TreeRoot,
    journal_end: u64,
}
impl GroupCommitReceipt {
    pub fn receipts_mut(&mut self) -> &mut [CommitReceipt] {
        &mut self.receipts
    }
    pub fn receipts(&self) -> &[CommitReceipt] {
        &self.receipts
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        &self.catalog
    }
    pub fn journal_end(&self) -> u64 {
        self.journal_end
    }
    pub fn journal_flushes(&self) -> u64 {
        self.journal_flushes
    }
}

pub(crate) struct GroupEntry {
    pub(crate) decision_pin_changes: Vec<crate::decision_retention::DecisionPinChange>,
    pub(crate) lifecycle_commit: crate::lifecycle_commit::LifecycleCommitCheck,
    pub(crate) writes: Vec<crate::WriteEntry>,
    pub(crate) registry: RootRegistry,
    pub(crate) resources: CommitResources,
    pub(crate) identity: TransactionIdentity,
    pub(crate) expected: HeadVersion,
    pub(crate) base: TreeRoot,
    pub(crate) catalog: TreeRoot,
    pub(crate) head: BranchHead,
    pub(crate) clock: ClockContext,
    pub(crate) allocations: Vec<PageId>,
}

impl<I: JournalIo> Journal<I> {
    pub fn commit_group(
        &mut self,
        prepared: Vec<PreparedTransaction>,
        allocator: &AppendAllocator<'_>,
        limits: GroupCommitLimits,
        cancel: &CancellationToken,
    ) -> Result<GroupCommitReceipt, TransactionError> {
        if prepared.is_empty() || prepared.len() > limits.transactions {
            return Err(TransactionError::Limit);
        }
        for transaction in &prepared {
            if allocator.store_id() != transaction.catalog_root().store_id() {
                return Err(TransactionError::ScopeMismatch);
            }
            allocator
                .seal_pages(transaction.allocated_pages())
                .map_err(orven_core::Error::from)?;
        }
        if cancel.is_cancelled() {
            let mut identities = Vec::new();
            identities.try_reserve_exact(prepared.len())?;
            let mut cleanup = None;
            for transaction in prepared {
                identities.push(transaction.identity().clone());
                if let Err(error) = transaction.abort() {
                    cleanup = Some(Box::new(error));
                }
            }
            return Err(TransactionError::GroupCancelled {
                identities,
                cleanup,
            });
        }
        let history = self.history()?;
        let first = prepared.first().ok_or(TransactionError::Limit)?;
        let base = first.expected_catalog_root().clone();
        if !history.catalog.same_version(&base) {
            return Err(orven_branch::BranchError::StaleCatalog.into());
        }
        let mut entries = Vec::new();
        entries.try_reserve_exact(prepared.len())?;
        let mut branches = HashSet::new();
        branches.try_reserve(prepared.len())?;
        let mut total = 0usize;
        for transaction in prepared {
            total = total
                .checked_add(transaction.allocated_pages().len())
                .filter(|total| *total <= limits.pages)
                .ok_or(TransactionError::Limit)?;
            if !transaction.expected_catalog_root().same_version(&base) {
                return Err(orven_branch::BranchError::StaleCatalog.into());
            }
            if history.seen.contains(transaction.identity().id()) {
                return Err(TransactionError::OutcomeAlreadyRecorded);
            }
            let key = transaction.identity().branch().bytes()?;
            if !branches.insert(key) {
                return Err(TransactionError::Limit);
            }
            self.check_branch(transaction.identity().branch())?;
            entries.push(transaction.into_group(cancel)?);
        }
        for owner in &entries {
            for authority in &owner.lifecycle_commit.temporal_authorities {
                for expected in &authority.heads {
                    if expected.identity() != owner.identity.branch()
                        && entries
                            .iter()
                            .any(|entry| entry.identity.branch() == expected.identity())
                    {
                        return Err(crate::TemporalError::StalePlan.into());
                    }
                }
            }
        }
        let registry = entries
            .first()
            .ok_or(TransactionError::Limit)?
            .registry
            .clone();
        if entries
            .iter()
            .any(|entry| !registry.same_authority(&entry.registry))
        {
            return Err(TransactionError::ScopeMismatch);
        }
        let source = AllocatorTreePages::new(allocator, base.database().clone());
        let reader = TreeReader::new(
            &source,
            base.store_id().clone(),
            base.database().clone(),
            base.page_size(),
        );
        let mut root = base.clone();
        let mut combined: Option<PreparedCatalog> = None;
        let mut allocations = Vec::new();
        allocations.try_reserve(total)?;
        for entry in &mut entries {
            cancel.check()?;
            let catalog = BranchCatalog::open(&reader, &root, cancel)?;
            let mut edit = catalog.edit(
                entry.identity.allocation_owner(),
                EditLimits::default(),
                cancel,
            )?;
            edit.apply_head(
                &entry.resources.permit,
                &entry.expected,
                entry.head.clone(),
                cancel,
            )?;
            for change in &entry.decision_pin_changes {
                change.apply(&mut edit, cancel)?;
            }
            let prepared = edit.prepare(allocator, cancel)?;
            if allocations.len() + entry.allocations.len() + prepared.allocated_pages().len()
                > limits.pages
            {
                return Err(TransactionError::Limit);
            }
            allocations.try_reserve(entry.allocations.len() + prepared.allocated_pages().len())?;
            allocations.extend_from_slice(&entry.allocations);
            allocations.extend_from_slice(prepared.allocated_pages());
            entry
                .allocations
                .try_reserve(prepared.allocated_pages().len())?;
            entry
                .allocations
                .extend_from_slice(prepared.allocated_pages());
            entry.base = root;
            root = prepared.root().clone();
            entry.catalog = root.clone();
            combined = Some(match combined {
                Some(previous) => previous.chain(prepared)?,
                None => prepared,
            });
        }
        let mut records = Vec::new();
        if history.pending_pages + allocations.len() > 65_536 {
            return Err(TransactionError::Limit);
        }
        let mut markers = Vec::new();
        markers.try_reserve_exact(entries.len())?;
        let mut sequences = Vec::new();
        sequences.try_reserve_exact(entries.len())?;
        let mut next_commit = CommitSequence::after(history.last_commit)?;
        for entry in &entries {
            records.try_reserve(
                entry
                    .allocations
                    .len()
                    .div_ceil(MAX_ALLOCATION_RECORD_PAGES)
                    + 2,
            )?;
            let begin = next_record(self.records, records.len())?;
            records.push(record(
                entry,
                begin,
                JournalBody::Begin {
                    catalog: entry.base.clone(),
                    head: entry.expected.head().clone(),
                    clock: entry.clock.effective_time(),
                },
            ));
            for pages in entry.allocations.chunks(MAX_ALLOCATION_RECORD_PAGES) {
                let mut copy = Vec::new();
                copy.try_reserve_exact(pages.len())?;
                copy.extend_from_slice(pages);
                records.push(record(
                    entry,
                    next_record(self.records, records.len())?,
                    JournalBody::Allocations { pages: copy },
                ));
            }
            let roots = next_record(self.records, records.len())?;
            records.push(record(
                entry,
                roots,
                JournalBody::Roots {
                    catalog: entry.catalog.clone(),
                    head: entry.head.clone(),
                },
            ));
            markers.push((begin, roots));
            sequences.push(next_commit);
            if entries.len() != sequences.len() {
                next_commit = next_commit.successor()?;
            }
        }
        records.try_reserve(entries.len())?;
        for ((entry, (begin, roots)), sequence) in entries.iter().zip(&markers).zip(&sequences) {
            records.push(record(
                entry,
                next_record(self.records, records.len())?,
                JournalBody::Commit {
                    begin_sequence: *begin,
                    roots_sequence: *roots,
                    commit_sequence: sequence.nonzero(),
                },
            ));
        }
        let encoded = self.preflight(&records)?;
        if encoded.iter().map(Vec::len).sum::<usize>() > limits.journal_bytes {
            return Err(TransactionError::Limit);
        }
        let mut receipts = Vec::new();
        receipts.try_reserve_exact(entries.len())?;
        let mut positions = Vec::new();
        positions.try_reserve_exact(entries.len())?;
        let mut identities = Vec::new();
        identities.try_reserve_exact(entries.len())?;
        identities.extend(entries.iter().map(|entry| entry.identity.clone()));
        let mut guard = registry.reserve_publication(
            &base,
            combined.ok_or(TransactionError::Limit)?,
            cancel,
        )?;
        allocator.persist_prepared_pages(&root, &allocations, cancel)?;
        let mut committing = false;
        for (index, (record, bytes)) in records.iter().zip(&encoded).enumerate() {
            if !committing && cancel.is_cancelled() {
                let cleanup = self
                    .abort_prefix(records.get(..index).ok_or(JournalError::Corruption)?)
                    .err()
                    .map(Box::new);
                return Err(TransactionError::GroupCancelled {
                    identities,
                    cleanup,
                });
            }
            if matches!(record.body, JournalBody::Commit { .. }) {
                if !committing {
                    for entry in &entries {
                        if let Err(error) = entry.lifecycle_commit.recheck() {
                            self.abort_prefix(
                                records.get(..index).ok_or(JournalError::Corruption)?,
                            )?;
                            return Err(error);
                        }
                    }
                    if let Err(error) = guard.begin_commit(cancel) {
                        if cancel.is_cancelled() {
                            let cleanup = self
                                .abort_prefix(records.get(..index).ok_or(JournalError::Corruption)?)
                                .err()
                                .map(Box::new);
                            return Err(TransactionError::GroupCancelled {
                                identities,
                                cleanup,
                            });
                        }
                        return Err(error.into());
                    }
                    committing = true;
                }
                if let Some(entry) = entries.get(positions.len())
                    && let Err(error) = entry.lifecycle_commit.recheck()
                {
                    return Err(TransactionError::GroupCommitIndeterminate {
                        identities,
                        source: Box::new(error),
                    });
                }
                match self.append_encoded(record.sequence, bytes) {
                    Ok(position) => positions.push(position),
                    Err(error) => {
                        return Err(TransactionError::GroupCommitIndeterminate {
                            identities,
                            source: Box::new(error.into()),
                        });
                    }
                }
            } else {
                self.append_encoded(record.sequence, bytes)?;
            }
        }
        let syncs_before = self.syncs;
        if let Err(error) = self.sync_commit() {
            return Err(TransactionError::GroupCommitIndeterminate {
                identities,
                source: Box::new(error.into()),
            });
        }
        let catalog =
            guard
                .publish()
                .map_err(|error| TransactionError::GroupCommitIndeterminate {
                    identities: identities.clone(),
                    source: Box::new(error.into()),
                })?;
        let acknowledgement = CommitEvidence {
            referenced_pages_persisted: true,
            commit_record_persisted: true,
            head_published: true,
        }
        .acknowledge(DurabilityMode::Synchronous)
        .map_err(orven_core::Error::from)?;
        for ((entry, position), sequence) in entries.into_iter().zip(positions).zip(sequences) {
            let changes = crate::CommittedChanges {
                identity: entry.identity.clone(),
                sequence,
                before: entry.expected.head().clone(),
                after: entry.head.clone(),
                writes: entry.writes,
            };
            let cleanup = entry.resources.release().err();
            receipts.push(CommitReceipt {
                changes: Some(changes),
                identity: entry.identity,
                head: entry.head,
                catalog: entry.catalog,
                position,
                sequence,
                acknowledgement,
                cleanup,
            });
        }
        if cancel.is_cancelled() {
            return Err(TransactionError::GroupCommitIndeterminate {
                identities,
                source: Box::new(orven_core::Error::new(orven_core::ErrorKind::Cancelled).into()),
            });
        }
        Ok(GroupCommitReceipt {
            journal_flushes: self.syncs.saturating_sub(syncs_before),
            receipts,
            catalog,
            journal_end: self.durable,
        })
    }
}

fn next_record(previous: u64, additional: usize) -> Result<NonZeroU64, JournalError> {
    previous
        .checked_add(additional as u64)
        .and_then(|value| value.checked_add(1))
        .and_then(NonZeroU64::new)
        .ok_or(JournalError::Sequence)
}
fn record(entry: &GroupEntry, sequence: NonZeroU64, body: JournalBody) -> JournalRecord {
    JournalRecord {
        sequence,
        transaction: entry.identity.id().clone(),
        branch: entry.identity.branch().clone(),
        body,
    }
}
impl<I: JournalIo> CommitCoordinator<I> {
    pub fn commit_group(
        &self,
        prepared: Vec<PreparedTransaction>,
        allocator: &AppendAllocator<'_>,
        limits: GroupCommitLimits,
        cancel: &CancellationToken,
    ) -> Result<GroupCommitReceipt, TransactionError> {
        let mut journal = self
            .journal
            .lock()
            .map_err(|_| TransactionError::Poisoned)?;
        journal.commit_group(prepared, allocator, limits, cancel)
    }
}
