use std::num::NonZeroU64;

use orven_branch::{PreparedCatalog, RootRegistry};
use orven_core::{
    cancellation::CancellationToken,
    clock::Timestamp,
    durability::{CommitEvidence, DurabilityMode},
};
use orven_storage::AppendAllocator;

use crate::{
    CommitReceipt, CommitSequence, TransactionError, TransactionIdentity,
    journal::{
        Journal, JournalBody, JournalError, JournalIo, JournalRecord, MAX_ALLOCATION_RECORD_PAGES,
    },
};

#[derive(Clone, Copy)]
enum CatalogChange {
    Pruning,
    Additions,
    History,
}
impl<I: JournalIo> Journal<I> {
    pub fn commit_history_maintenance(
        &mut self,
        prepared: PreparedCatalog,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'_>,
        clock: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        self.commit_catalog_change(
            prepared,
            registry,
            allocator,
            clock,
            CatalogChange::History,
            cancel,
        )
    }

    pub fn commit_pruning(
        &mut self,
        prepared: PreparedCatalog,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'_>,
        clock: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        self.commit_catalog_change(
            prepared,
            registry,
            allocator,
            clock,
            CatalogChange::Pruning,
            cancel,
        )
    }
    pub fn commit_catalog_additions(
        &mut self,
        prepared: PreparedCatalog,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'_>,
        clock: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        self.commit_catalog_change(
            prepared,
            registry,
            allocator,
            clock,
            CatalogChange::Additions,
            cancel,
        )
    }
    fn commit_catalog_change(
        &mut self,
        prepared: PreparedCatalog,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'_>,
        clock: Timestamp,
        change: CatalogChange,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        cancel.check()?;
        let base = registry.root()?;
        let history = self.history()?;
        if !base.same_version(&history.catalog) {
            return Err(orven_branch::BranchError::StaleCatalog.into());
        }
        let mut allocations = Vec::new();
        if prepared.allocated_pages().is_empty()
            || history
                .pending_pages
                .saturating_add(prepared.allocated_pages().len())
                > 65536
        {
            return Err(TransactionError::Limit);
        }
        allocations.try_reserve_exact(prepared.allocated_pages().len())?;
        allocations.extend_from_slice(prepared.allocated_pages());
        let _persisted = allocator.persist_prepared_pages(prepared.root(), &allocations, cancel)?;
        let (mut guard, branch, head) = match change {
            CatalogChange::Additions => {
                registry.reserve_catalog_additions(&base, prepared, cancel)?
            }
            CatalogChange::Pruning => registry.reserve_pruning(&base, prepared, cancel)?,
            CatalogChange::History => {
                registry.reserve_history_maintenance(&base, prepared, cancel)?
            }
        };
        let identity = TransactionIdentity::generate(branch.clone())?;
        let mut records = Vec::new();
        records.try_reserve_exact(allocations.len().div_ceil(MAX_ALLOCATION_RECORD_PAGES) + 3)?;
        let mut push = |body| -> Result<NonZeroU64, TransactionError> {
            let sequence = self
                .records
                .checked_add(records.len() as u64)
                .and_then(|value| value.checked_add(1))
                .and_then(NonZeroU64::new)
                .ok_or(JournalError::Sequence)?;
            records.push(JournalRecord {
                sequence,
                transaction: identity.id().clone(),
                branch: branch.clone(),
                body,
            });
            Ok(sequence)
        };
        let begin = push(JournalBody::Begin {
            catalog: base,
            head: head.clone(),
            clock,
        })?;
        for pages in allocations.chunks(MAX_ALLOCATION_RECORD_PAGES) {
            push(JournalBody::Allocations {
                pages: pages.to_vec(),
            })?;
        }
        let roots = push(JournalBody::Roots {
            catalog: guard.root()?.clone(),
            head: head.clone(),
        })?;
        let sequence = CommitSequence::after(history.last_commit)?;
        push(JournalBody::Commit {
            begin_sequence: begin,
            roots_sequence: roots,
            commit_sequence: sequence.nonzero(),
        })?;
        let encoded = self.preflight(&records)?;
        let mut marker = None;
        for (index, (record, bytes)) in records.iter().zip(&encoded).enumerate() {
            if cancel.is_cancelled() {
                let cleanup = self
                    .abort_prefix(records.get(..index).ok_or(JournalError::Corruption)?)
                    .err()
                    .map(Box::new);
                return Err(TransactionError::Cancelled {
                    identity: Box::new(identity),
                    cleanup,
                });
            }
            if matches!(record.body, JournalBody::Commit { .. }) {
                if let Err(error) = guard.begin_commit(cancel) {
                    if cancel.is_cancelled() {
                        let cleanup = self
                            .abort_prefix(records.get(..index).ok_or(JournalError::Corruption)?)
                            .err()
                            .map(Box::new);
                        return Err(TransactionError::Cancelled {
                            identity: Box::new(identity),
                            cleanup,
                        });
                    }
                    return Err(error.into());
                }
                let persisted = self
                    .append_encoded(record.sequence, bytes)
                    .and_then(|position| self.sync_commit().map(|_| position));
                marker =
                    Some(
                        persisted.map_err(|error| TransactionError::CommitIndeterminate {
                            identity: Box::new(identity.clone()),
                            source: Box::new(error.into()),
                        })?,
                    );
            } else {
                self.append_encoded(record.sequence, bytes)?;
            }
        }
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
        Ok(CommitReceipt {
            changes: None,
            identity,
            head,
            catalog,
            position: marker.ok_or(JournalError::Corruption)?,
            sequence,
            acknowledgement,
            cleanup: None,
        })
    }
}
