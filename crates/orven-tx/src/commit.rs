use std::num::NonZeroU64;

use orven_branch::{BranchHead, HeadVersion, PublicationGuard, RootPin, WriterPermit};
use orven_core::durability::{CommitAcknowledgement, CommitEvidence, DurabilityMode};
use orven_core::{cancellation::CancellationToken, clock::ClockContext, page::PageId};
use orven_storage::tree::TreeRoot;

use crate::{
    TransactionError, TransactionIdentity,
    coordinator::Admission,
    journal::{
        Journal, JournalBody, JournalError, JournalIo, JournalPosition, JournalRecord,
        MAX_ALLOCATION_RECORD_PAGES,
    },
};

pub(crate) struct CommitResources {
    pub(crate) admission: Admission,
    pub(crate) pin: RootPin,
    pub(crate) permit: WriterPermit,
}
impl CommitResources {
    pub(crate) fn release(self) -> Result<(), TransactionError> {
        let writer = self.permit.release().err();
        let pin = self.pin.release().err();
        let admission_failed = self.admission.release().is_err();
        if writer.is_some() || pin.is_some() || admission_failed {
            return Err(TransactionError::AbortCleanup {
                writer,
                pin,
                admission_failed,
            });
        }
        Ok(())
    }
}
pub(crate) struct ReservedTransaction {
    pub(crate) lifecycle_commit: crate::lifecycle_commit::LifecycleCommitCheck,
    pub(crate) writes: Vec<crate::WriteEntry>,
    pub(crate) guard: PublicationGuard,
    pub(crate) resources: CommitResources,
    pub(crate) identity: TransactionIdentity,
    pub(crate) expected: HeadVersion,
    pub(crate) expected_catalog: TreeRoot,
    pub(crate) head: BranchHead,
    pub(crate) clock: ClockContext,
    pub(crate) allocations: Vec<PageId>,
}

#[must_use = "a flushed commit marker must be published or recovered"]
pub struct DurableCommit {
    pub(crate) before: BranchHead,
    pub(crate) writes: Vec<crate::WriteEntry>,
    pub(crate) guard: PublicationGuard,
    pub(crate) resources: CommitResources,
    pub(crate) identity: TransactionIdentity,
    pub(crate) head: BranchHead,
    pub(crate) position: JournalPosition,
    pub(crate) sequence: crate::CommitSequence,
}
impl DurableCommit {
    pub fn publish(self) -> Result<CommitReceipt, TransactionError> {
        let Self {
            before,
            writes,
            guard,
            resources,
            identity,
            head,
            position,
            sequence,
        } = self;
        let catalog = guard
            .publish()
            .map_err(|error| TransactionError::CommitIndeterminate {
                identity: Box::new(identity.clone()),
                source: Box::new(error.into()),
            })?;
        let acknowledgement = CommitEvidence {
            referenced_pages_persisted: true,
            commit_record_persisted: true,
            head_published: true,
        }
        .acknowledge(DurabilityMode::Synchronous)
        .map_err(orven_core::Error::from)?;
        let cleanup = resources.release().err();
        let changes = crate::CommittedChanges {
            identity: identity.clone(),
            sequence,
            before,
            after: head.clone(),
            writes,
        };
        Ok(CommitReceipt {
            changes: Some(changes),
            identity,
            head,
            catalog,
            position,
            sequence,
            acknowledgement,
            cleanup,
        })
    }
    pub fn identity(&self) -> &TransactionIdentity {
        &self.identity
    }
    pub fn head(&self) -> &BranchHead {
        &self.head
    }
    pub fn marker(&self) -> JournalPosition {
        self.position
    }
    pub fn commit_sequence(&self) -> crate::CommitSequence {
        self.sequence
    }
    pub fn catalog_root(&self) -> Result<&TreeRoot, TransactionError> {
        Ok(self.guard.root()?)
    }
    pub fn abandon_for_recovery(self) -> Result<(), TransactionError> {
        let Self {
            guard, resources, ..
        } = self;
        drop(guard);
        resources.release()
    }
}

pub struct CommitReceipt {
    pub(crate) changes: Option<crate::CommittedChanges>,
    pub(crate) identity: TransactionIdentity,
    pub(crate) head: BranchHead,
    pub(crate) catalog: TreeRoot,
    pub(crate) position: JournalPosition,
    pub(crate) sequence: crate::CommitSequence,
    pub(crate) acknowledgement: CommitAcknowledgement,
    pub(crate) cleanup: Option<TransactionError>,
}
impl CommitReceipt {
    pub fn changes(&self) -> Option<&crate::CommittedChanges> {
        self.changes.as_ref()
    }
    pub fn take_changes(&mut self) -> Option<crate::CommittedChanges> {
        self.changes.take()
    }
    pub fn identity(&self) -> &TransactionIdentity {
        &self.identity
    }
    pub fn head(&self) -> &BranchHead {
        &self.head
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        &self.catalog
    }
    pub fn marker(&self) -> JournalPosition {
        self.position
    }
    pub fn commit_sequence(&self) -> crate::CommitSequence {
        self.sequence
    }
    pub fn acknowledgement(&self) -> CommitAcknowledgement {
        self.acknowledgement
    }
    pub fn cleanup_error(&self) -> Option<&TransactionError> {
        self.cleanup.as_ref()
    }
}

impl<I: JournalIo> Journal<I> {
    pub fn commit(
        &mut self,
        prepared: crate::PreparedTransaction,
        allocator: &orven_storage::AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        self.commit_with_mode(prepared, allocator, DurabilityMode::Synchronous, cancel)
    }
    pub fn commit_with_mode(
        &mut self,
        prepared: crate::PreparedTransaction,
        allocator: &orven_storage::AppendAllocator<'_>,
        mode: DurabilityMode,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        crate::durability::require_supported(mode)?;
        self.record_commit(prepared.persist_pages(allocator, cancel)?, cancel)?
            .publish_with_cancellation(cancel)
    }
    pub fn record_commit(
        &mut self,
        ordered: crate::OrderedTransaction,
        cancel: &CancellationToken,
    ) -> Result<DurableCommit, TransactionError> {
        if cancel.is_cancelled() {
            let identity = Box::new(ordered.transaction().identity().clone());
            let cleanup = ordered.abort().err().map(Box::new);
            return Err(TransactionError::Cancelled { identity, cleanup });
        }
        let history = self.history()?;
        let prepared = ordered.prepared;
        if !history
            .catalog
            .same_version(prepared.expected_catalog_root())
        {
            return Err(orven_branch::BranchError::StaleCatalog.into());
        }
        if history.seen.contains(prepared.identity().id()) {
            return Err(TransactionError::OutcomeAlreadyRecorded);
        }
        let mut reserved = prepared.reserve(cancel)?;
        if history.pending_pages + reserved.allocations.len() > 65_536 {
            return Err(TransactionError::Limit);
        }
        let mut records = Vec::new();
        records.try_reserve_exact(
            reserved
                .allocations
                .len()
                .div_ceil(MAX_ALLOCATION_RECORD_PAGES)
                + 3,
        )?;
        let mut push = |body| -> Result<NonZeroU64, TransactionError> {
            let sequence = NonZeroU64::new(self.records + records.len() as u64 + 1)
                .ok_or(JournalError::Sequence)?;
            records.push(JournalRecord {
                sequence,
                transaction: reserved.identity.id().clone(),
                branch: reserved.identity.branch().clone(),
                body,
            });
            Ok(sequence)
        };
        let begin = push(JournalBody::Begin {
            catalog: reserved.expected_catalog.clone(),
            head: reserved.expected.head().clone(),
            clock: reserved.clock.effective_time(),
        })?;
        for pages in reserved.allocations.chunks(MAX_ALLOCATION_RECORD_PAGES) {
            let mut copy = Vec::new();
            copy.try_reserve_exact(pages.len())?;
            copy.extend_from_slice(pages);
            push(JournalBody::Allocations { pages: copy })?;
        }
        let roots = push(JournalBody::Roots {
            catalog: reserved.guard.root()?.clone(),
            head: reserved.head.clone(),
        })?;
        let sequence = crate::CommitSequence::after(history.last_commit)?;
        push(JournalBody::Commit {
            begin_sequence: begin,
            roots_sequence: roots,
            commit_sequence: sequence.nonzero(),
        })?;
        reserved.lifecycle_commit.recheck()?;
        let encoded = self.preflight(&records)?;
        let mut marker = None;
        for (index, (record, bytes)) in records.iter().zip(&encoded).enumerate() {
            if cancel.is_cancelled() {
                let cleanup = self
                    .abort_prefix(records.get(..index).ok_or(JournalError::Corruption)?)
                    .err()
                    .map(Box::new);
                return Err(TransactionError::Cancelled {
                    identity: Box::new(reserved.identity.clone()),
                    cleanup,
                });
            }
            if matches!(record.body, JournalBody::Commit { .. }) {
                if let Err(error) = reserved.lifecycle_commit.recheck() {
                    self.abort_prefix(records.get(..index).ok_or(JournalError::Corruption)?)?;
                    return Err(error);
                }
                if let Err(error) = reserved.guard.begin_commit(cancel) {
                    if cancel.is_cancelled() {
                        let cleanup = self
                            .abort_prefix(records.get(..index).ok_or(JournalError::Corruption)?)
                            .err()
                            .map(Box::new);
                        return Err(TransactionError::Cancelled {
                            identity: Box::new(reserved.identity.clone()),
                            cleanup,
                        });
                    }
                    return Err(error.into());
                }
                let result = self
                    .append_encoded(record.sequence, bytes)
                    .and_then(|position| self.sync_commit().map(|_| position));
                match result {
                    Ok(position) => marker = Some(position),
                    Err(error) => {
                        return Err(TransactionError::CommitIndeterminate {
                            identity: Box::new(reserved.identity.clone()),
                            source: Box::new(error.into()),
                        });
                    }
                }
            } else {
                self.append_encoded(record.sequence, bytes)?;
            }
        }
        let position = marker.ok_or(JournalError::Corruption)?;
        let durable = DurableCommit {
            before: reserved.expected.head().clone(),
            writes: reserved.writes,
            guard: reserved.guard,
            resources: reserved.resources,
            identity: reserved.identity,
            head: reserved.head,
            position,
            sequence,
        };
        if cancel.is_cancelled() {
            let receipt = durable.publish()?;
            return Err(TransactionError::CommitIndeterminate {
                identity: Box::new(receipt.identity().clone()),
                source: Box::new(orven_core::Error::new(orven_core::ErrorKind::Cancelled).into()),
            });
        }
        Ok(durable)
    }
}
