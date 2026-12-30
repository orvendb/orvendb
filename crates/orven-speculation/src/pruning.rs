use orven_branch::{
    BranchCatalog, BranchHead, BranchIdentity, BranchKind, PreparedCatalog, RootRegistry,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::{
    AllocationOwner, AppendAllocator,
    tree::{EditLimits, TreeReader, TreeRoot},
};

use crate::{CandidateResult, ExecutionError, ReferenceError};

pub struct PruningRequest<'a> {
    pub selected: &'a [&'a CandidateResult],
    pub owner: AllocationOwner,
    pub limits: EditLimits,
}
pub struct PreparedPruning {
    prepared: PreparedCatalog,
    base: TreeRoot,
    main: BranchIdentity,
    main_head: BranchHead,
    candidates: usize,
    clock: orven_core::clock::Timestamp,
}
pub struct PublishedPruning {
    pub receipt: orven_tx::CommitReceipt,
    pub catalog_root: TreeRoot,
    pub discarded_candidates: usize,
}
impl PreparedPruning {
    pub fn prepare<R: PageReader + ?Sized>(
        reader: &TreeReader<'_, R>,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'_>,
        request: PruningRequest<'_>,
        cancellation: &CancellationToken,
    ) -> Result<Self, ReferenceError> {
        let run = || -> Result<Self, orven_branch::BranchError> {
            if request.selected.is_empty() || request.selected.len() > 4096 {
                return Err(orven_branch::BranchError::InvalidMetadata);
            }
            let base = registry.root()?;
            let catalog = BranchCatalog::open(reader, &base, cancellation)?;
            let main = catalog
                .main(cancellation)?
                .ok_or(orven_branch::BranchError::BranchMissing)?;
            if request.owner.scope.database != *base.database() {
                return Err(orven_branch::BranchError::ScopeMismatch);
            }
            let mut targets = Vec::new();
            targets.try_reserve_exact(request.selected.len())?;
            for result in request.selected {
                let identity = result.attribution().branch();
                let entry = catalog
                    .read_entry(identity, cancellation)?
                    .ok_or(orven_branch::BranchError::BranchMissing)?;
                if entry.metadata().kind() == BranchKind::Main {
                    return Err(orven_branch::BranchError::ProtectedMain);
                }
                if entry.metadata().head().root() != result.attribution().root() {
                    return Err(orven_branch::BranchError::StaleCatalog);
                }
                if targets.iter().any(|(previous, _)| previous == identity) {
                    return Err(orven_branch::BranchError::InvalidMetadata);
                }
                targets.push((identity.clone(), entry.metadata().head().generation()));
            }
            let mut edit = catalog.edit(request.owner, request.limits, cancellation)?;
            for (identity, generation) in targets {
                edit.mark_for_deletion(&identity, generation, cancellation)?;
            }
            let prepared = edit.prepare(allocator, cancellation)?;
            Ok(Self {
                prepared,
                base,
                main: main.metadata().identity().clone(),
                main_head: main.metadata().head().clone(),
                candidates: request.selected.len(),
                clock: request
                    .selected
                    .first()
                    .ok_or(orven_branch::BranchError::InvalidMetadata)?
                    .attribution()
                    .clock()
                    .effective_time(),
            })
        };
        run().map_err(|error| ReferenceError::Execution(ExecutionError::Branch(error)))
    }
    pub fn commit<I: orven_tx::journal::JournalIo>(
        self,
        journal: &mut orven_tx::journal::Journal<I>,
        registry: &RootRegistry,
        allocator: &AppendAllocator<'_>,
        cancellation: &CancellationToken,
    ) -> Result<PublishedPruning, ReferenceError> {
        let run = || -> Result<PublishedPruning, orven_tx::TransactionError> {
            if registry
                .entry(&self.main)?
                .as_ref()
                .map(|entry| entry.metadata().head())
                != Some(&self.main_head)
            {
                return Err(orven_branch::BranchError::StaleCatalog.into());
            }
            if registry.root()? != self.base {
                return Err(orven_branch::BranchError::StaleCatalog.into());
            }
            let receipt = journal.commit_pruning(
                self.prepared,
                registry,
                allocator,
                self.clock,
                cancellation,
            )?;
            let catalog_root = receipt.catalog_root().clone();
            Ok(PublishedPruning {
                receipt,
                catalog_root,
                discarded_candidates: self.candidates,
            })
        };
        run().map_err(ReferenceError::from)
    }
}
