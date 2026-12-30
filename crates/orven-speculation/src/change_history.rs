use std::collections::VecDeque;

use orven_branch::{BranchHead, BranchIdentity};
use orven_catalog::{RootKey, RootKind};
use orven_core::{identifier::StoreId, page::PageReader, scope::DatabaseScope};
use orven_storage::tree::{LeafValue, TreeReader};
use orven_tx::{CommitSequence, CommittedChanges};

use crate::{
    DirectResult, Filter, ReferenceError, ScanLimits, SumValue, WorkContext, direct_count,
    direct_sum,
};

#[derive(Clone, Copy, Debug)]
pub struct ChangeHistoryLimits {
    pub maximum_batches: usize,
    pub maximum_bytes: usize,
}
impl Default for ChangeHistoryLimits {
    fn default() -> Self {
        Self {
            maximum_batches: 1024,
            maximum_bytes: 67_108_864,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DirectReason {
    ForcedReference,
    DeltaCost,
    SemanticInvalidated,
    IncompatibleScope,
    MissingBaseline,
    DeltaBudget,
    InvalidChangeChain,
    MissingHistory,
    RetentionGap,
    UnmaterializedBefore,
    MetadataChanged,
    UnusableRows,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoverageStatus {
    Complete,
    DirectRequired(DirectReason),
}
#[derive(Clone)]
pub struct ChangeWindow {
    branch: BranchIdentity,
    before: BranchHead,
    after: BranchHead,
    before_sequence: u64,
    after_sequence: CommitSequence,
}
impl ChangeWindow {
    pub fn new(
        branch: BranchIdentity,
        before: BranchHead,
        after: BranchHead,
        before_sequence: u64,
        after_sequence: CommitSequence,
    ) -> Result<Self, ReferenceError> {
        for head in [&before, &after] {
            if head.root().store_id() != branch.store_id()
                || head.root().database() != branch.database()
            {
                return Err(ReferenceError::Scope);
            }
        }
        if before.root().page_size() != after.root().page_size()
            || before_sequence > after_sequence.get()
            || (before != after && before_sequence == after_sequence.get())
            || before.generation() > after.generation()
            || ((before.generation() == after.generation()) != (before == after))
        {
            return Err(ReferenceError::ChangeChain);
        }
        Ok(Self {
            branch,
            before,
            after,
            before_sequence,
            after_sequence,
        })
    }
    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn before_head(&self) -> &BranchHead {
        &self.before
    }
    pub fn after_head(&self) -> &BranchHead {
        &self.after
    }
    pub fn before_sequence(&self) -> u64 {
        self.before_sequence
    }
    pub fn after_sequence(&self) -> CommitSequence {
        self.after_sequence
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetentionReport {
    pub retained: bool,
    pub evicted_batches: usize,
    pub retained_bytes: usize,
    pub discarded_through: u64,
}
pub struct ChangeHistory {
    store: StoreId,
    database: DatabaseScope,
    limits: ChangeHistoryLimits,
    batches: VecDeque<CommittedChanges>,
    bytes: usize,
    last_sequence: u64,
    discarded_through: u64,
}
pub struct ChangeCoverage<'a> {
    examined_batches: u64,
    examined_entries: u64,
    window: ChangeWindow,
    collection: RootKey,
    batches: Vec<&'a CommittedChanges>,
    status: CoverageStatus,
}
impl ChangeHistory {
    pub fn new(
        scope: &BranchIdentity,
        mut limits: ChangeHistoryLimits,
    ) -> Result<Self, ReferenceError> {
        if limits.maximum_batches == 0
            || limits.maximum_batches > 65_536
            || limits.maximum_bytes == 0
            || limits.maximum_bytes > 1_073_741_824
        {
            return Err(ReferenceError::Limit);
        }
        let mut batches = VecDeque::new();
        limits.maximum_batches = limits
            .maximum_batches
            .min((limits.maximum_bytes / 8192).max(1));
        batches.try_reserve_exact(limits.maximum_batches)?;
        let fixed = size_of::<Self>()
            + scope.store_id().as_str().len()
            + scope.database().namespace.as_str().len()
            + scope.database().database.as_str().len()
            + batches.capacity() * size_of::<CommittedChanges>();
        if fixed > limits.maximum_bytes {
            return Err(ReferenceError::Limit);
        }
        Ok(Self {
            store: scope.store_id().clone(),
            database: scope.database().clone(),
            limits,
            batches,
            bytes: fixed,
            last_sequence: 0,
            discarded_through: 0,
        })
    }
    pub fn append(&mut self, changes: CommittedChanges) -> Result<RetentionReport, ReferenceError> {
        let branch = changes.identity().branch();
        if branch.store_id() != &self.store || branch.database() != &self.database {
            return Err(ReferenceError::Scope);
        }
        let sequence = changes.commit_sequence().get();
        if self
            .batches
            .iter()
            .any(|batch| batch.commit_sequence().get() == sequence)
        {
            return Err(ReferenceError::ChangeChain);
        }
        if sequence <= self.discarded_through {
            return Ok(RetentionReport {
                retained: false,
                evicted_batches: 0,
                retained_bytes: self.bytes,
                discarded_through: self.discarded_through,
            });
        }
        let bytes = changes.memory_bytes();
        let mut evicted = 0;
        while !self.batches.is_empty()
            && (self.batches.len() >= self.limits.maximum_batches
                || self.bytes.saturating_add(bytes) > self.limits.maximum_bytes)
        {
            if self
                .batches
                .front()
                .is_some_and(|batch| batch.commit_sequence().get() > sequence)
            {
                break;
            }
            self.evict()?;
            evicted += 1;
        }
        let retained = self.batches.len() < self.limits.maximum_batches
            && self
                .bytes
                .checked_add(bytes)
                .is_some_and(|bytes| bytes <= self.limits.maximum_bytes);
        if retained {
            self.bytes += bytes;
            let position = self
                .batches
                .iter()
                .position(|batch| batch.commit_sequence().get() > sequence)
                .unwrap_or(self.batches.len());
            self.batches.insert(position, changes);
        } else {
            self.discarded_through = self.discarded_through.max(sequence);
        }
        self.last_sequence = self.last_sequence.max(sequence);
        Ok(RetentionReport {
            retained,
            evicted_batches: evicted,
            retained_bytes: self.bytes,
            discarded_through: self.discarded_through,
        })
    }
    fn evict(&mut self) -> Result<(), ReferenceError> {
        let removed = self
            .batches
            .pop_front()
            .ok_or(ReferenceError::ChangeChain)?;
        self.bytes = self
            .bytes
            .checked_sub(removed.memory_bytes())
            .ok_or(ReferenceError::ChangeChain)?;
        self.discarded_through = removed.commit_sequence().get();
        Ok(())
    }
    pub fn forget_through(&mut self, sequence: u64) -> Result<(), ReferenceError> {
        if sequence > self.last_sequence {
            return Err(ReferenceError::ChangeChain);
        }
        while self
            .batches
            .front()
            .is_some_and(|batch| batch.commit_sequence().get() <= sequence)
        {
            self.evict()?;
        }
        self.discarded_through = self.discarded_through.max(sequence);
        Ok(())
    }
    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }
    pub fn coverage(
        &self,
        window: ChangeWindow,
        collection: RootKey,
    ) -> Result<ChangeCoverage<'_>, ReferenceError> {
        if window.branch.store_id() != &self.store
            || window.branch.database() != &self.database
            || collection.kind() != RootKind::Collection
        {
            return Err(ReferenceError::Scope);
        }
        let mut coverage = ChangeCoverage {
            examined_batches: 0,
            examined_entries: 0,
            window,
            collection,
            batches: Vec::new(),
            status: CoverageStatus::Complete,
        };
        if coverage.window.before == coverage.window.after {
            return Ok(coverage);
        }
        if coverage.window.before_sequence < self.discarded_through {
            coverage.status = CoverageStatus::DirectRequired(DirectReason::RetentionGap);
            return Ok(coverage);
        }
        let mut expected = &coverage.window.before;
        let mut previous = coverage.window.before_sequence;
        for batch in &self.batches {
            coverage.examined_batches += 1;
            let sequence = batch.commit_sequence().get();
            if batch.identity().branch() != &coverage.window.branch
                || sequence <= coverage.window.before_sequence
                || sequence > coverage.window.after_sequence.get()
            {
                continue;
            }
            if batch.before_head() != expected
                || sequence <= previous
                || expected.generation().get().checked_add(1)
                    != Some(batch.after_head().generation().get())
            {
                coverage.status = CoverageStatus::DirectRequired(DirectReason::MissingHistory);
                return Ok(coverage);
            }
            for entry in batch.entries() {
                coverage.examined_entries += 1;
                if entry.root_key().kind() == RootKind::Internal {
                    coverage.status = CoverageStatus::DirectRequired(DirectReason::MetadataChanged);
                }
                if entry.root_key() == &coverage.collection
                    && matches!(entry.before(), Some(LeafValue::Overflow(_)))
                {
                    coverage.status =
                        CoverageStatus::DirectRequired(DirectReason::UnmaterializedBefore);
                }
            }
            coverage.batches.try_reserve(1)?;
            coverage.batches.push(batch);
            expected = batch.after_head();
            previous = sequence;
        }
        if expected != &coverage.window.after {
            coverage.status = CoverageStatus::DirectRequired(DirectReason::MissingHistory);
        }
        Ok(coverage)
    }
}
impl ChangeCoverage<'_> {
    pub fn examined_batches(&self) -> u64 {
        self.examined_batches
    }
    pub fn examined_entries(&self) -> u64 {
        self.examined_entries
    }
    pub fn status(&self) -> CoverageStatus {
        self.status
    }
    pub fn window(&self) -> &ChangeWindow {
        &self.window
    }
    pub fn collection(&self) -> &RootKey {
        &self.collection
    }
    pub fn batches(&self) -> &[&CommittedChanges] {
        &self.batches
    }
    fn check_work(&self, work: &WorkContext) -> Result<(), ReferenceError> {
        work.check()?;
        if work.descriptor().branch() != &self.window.branch
            || work.descriptor().root() != self.window.after.root()
        {
            return Err(ReferenceError::Scope);
        }
        Ok(())
    }
    pub fn direct_count_if_required<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        work: &mut WorkContext,
        filter: &Filter,
        limits: ScanLimits,
    ) -> Result<Option<DirectResult<u64>>, ReferenceError> {
        self.check_work(work)?;
        if self.status == CoverageStatus::Complete {
            Ok(None)
        } else {
            Ok(Some(direct_count(
                reader,
                work,
                &self.collection,
                filter,
                limits,
            )?))
        }
    }
    pub fn direct_sum_if_required<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        work: &mut WorkContext,
        filter: &Filter,
        field: &str,
        limits: ScanLimits,
    ) -> Result<Option<DirectResult<SumValue>>, ReferenceError> {
        self.check_work(work)?;
        if self.status == CoverageStatus::Complete {
            Ok(None)
        } else {
            Ok(Some(direct_sum(
                reader,
                work,
                &self.collection,
                filter,
                field,
                limits,
            )?))
        }
    }
}
