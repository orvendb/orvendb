use orven_branch::{
    BranchCatalog, BranchHead, BranchSelector, HeadVersion, PreparedCatalog, RootPin, RootRegistry,
    WriterPermit,
};
use orven_catalog::CatalogRoots;
use orven_core::{
    Revision, cancellation::CancellationToken, clock::ClockContext, page::PageReader,
};
use orven_storage::{
    AppendAllocator,
    tree::{
        EditLimits, FrozenOverflow, LeafValue, LocalTreeRoot, OverflowWriteLimits, PrivateLeaf,
        TreeError, TreeRoot,
    },
};

use crate::{
    ReadObservation, Transaction, TransactionError, TransactionIdentity, ValidatedTransaction,
    WriteEntry, coordinator::Admission,
};

#[must_use = "preparation does not publish or acknowledge a durable commit"]
pub struct PreparedTransaction {
    decision_pin_changes: Vec<crate::decision_retention::DecisionPinChange>,
    lifecycle_commit: crate::lifecycle_commit::LifecycleCommitCheck,
    pub(crate) allocations: Vec<orven_core::page::PageId>,
    registry: RootRegistry,
    permit: WriterPermit,
    admission: Admission,
    pin: RootPin,
    expected: HeadVersion,
    expected_catalog: TreeRoot,
    head: BranchHead,
    clock: ClockContext,
    roots: CatalogRoots,
    catalog: PreparedCatalog,
    reads: Vec<ReadObservation>,
    writes: Vec<WriteEntry>,
}

impl PreparedTransaction {
    pub(crate) fn into_group(
        self,
        cancel: &CancellationToken,
    ) -> Result<crate::group_commit::GroupEntry, TransactionError> {
        self.recheck(cancel)?;
        let Self {
            decision_pin_changes,
            lifecycle_commit,
            registry,
            catalog,
            admission,
            permit,
            pin,
            expected,
            expected_catalog,
            head,
            clock,
            allocations,
            writes,
            ..
        } = self;
        drop(catalog);
        let identity = admission.identity.clone();
        Ok(crate::group_commit::GroupEntry {
            decision_pin_changes,
            lifecycle_commit,
            writes,
            registry,
            resources: crate::commit::CommitResources {
                admission,
                permit,
                pin,
            },
            identity,
            expected,
            base: expected_catalog.clone(),
            catalog: expected_catalog,
            head,
            clock,
            allocations,
        })
    }
    pub(crate) fn reserve(
        self,
        cancel: &CancellationToken,
    ) -> Result<crate::commit::ReservedTransaction, TransactionError> {
        self.recheck(cancel)?;
        let Self {
            lifecycle_commit,
            registry,
            catalog,
            admission,
            permit,
            pin,
            expected,
            expected_catalog,
            head,
            clock,
            allocations,
            writes,
            ..
        } = self;
        let identity = admission.identity.clone();
        let guard = registry.reserve_publication(&expected_catalog, catalog, cancel)?;
        Ok(crate::commit::ReservedTransaction {
            lifecycle_commit,
            writes,
            guard,
            resources: crate::commit::CommitResources {
                admission,
                permit,
                pin,
            },
            identity,
            expected,
            expected_catalog,
            head,
            clock,
            allocations,
        })
    }
    pub fn allocated_pages(&self) -> &[orven_core::page::PageId] {
        &self.allocations
    }
    pub fn identity(&self) -> &TransactionIdentity {
        &self.admission.identity
    }
    pub fn expected_head(&self) -> &HeadVersion {
        &self.expected
    }
    pub fn expected_catalog_root(&self) -> &TreeRoot {
        &self.expected_catalog
    }
    pub fn head(&self) -> &BranchHead {
        &self.head
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        self.catalog.root()
    }
    pub fn clock(&self) -> ClockContext {
        self.clock
    }
    pub fn roots(&self) -> &CatalogRoots {
        &self.roots
    }
    pub fn read_set(&self) -> &[ReadObservation] {
        &self.reads
    }
    pub fn write_set(&self) -> &[WriteEntry] {
        &self.writes
    }

    pub fn recheck(&self, cancel: &CancellationToken) -> Result<(), TransactionError> {
        self.lifecycle_commit.recheck()?;
        crate::validation::check_head(&self.permit, &self.expected, cancel)?;
        if !self.registry.root()?.same_version(&self.expected_catalog) {
            return Err(orven_branch::BranchError::StaleCatalog.into());
        }
        Ok(())
    }

    pub fn abort(self) -> Result<(), TransactionError> {
        let Self {
            catalog,
            roots,
            reads,
            writes,
            pin,
            admission,
            permit,
            ..
        } = self;
        drop(catalog);
        drop(roots);
        drop(reads);
        drop(writes);
        let writer = permit.release().err();
        let pin = pin.release().err();
        let admission_failed = admission.release().is_err();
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

fn next_revision(previous: Revision) -> Result<Revision, TransactionError> {
    for _ in 0..8 {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes)
            .map_err(|error| orven_core::Error::with_source(orven_core::ErrorKind::Io, error))?;
        let revision = Revision::from_bytes(bytes);
        if revision != previous {
            return Ok(revision);
        }
    }
    Err(TransactionError::Limit)
}

impl<R: PageReader + ?Sized> ValidatedTransaction<'_, '_, R> {
    pub fn prepare(
        self,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<PreparedTransaction, TransactionError> {
        self.recheck(cancel)?;
        if self.transaction.writes.is_empty() {
            return Err(TransactionError::EmptyWriteSet);
        }
        let Self {
            registry,
            permit,
            transaction,
        } = self;
        let Transaction {
            decision_pin_changes,
            lifecycle_commit,
            reader,
            admission,
            expected,
            pin,
            clock,
            mut roots,
            reads,
            mut writes,
            read_bytes,
            write_bytes,
            limits,
            ..
        } = transaction;
        let mut tracked = read_bytes
            .checked_add(write_bytes)
            .filter(|bytes| *bytes <= limits.maximum_bytes())
            .ok_or(TransactionError::Limit)?;
        for entry in &mut writes {
            cancel.check()?;
            let remaining = limits
                .maximum_bytes()
                .checked_sub(tracked)
                .ok_or(TransactionError::Limit)?;
            tracked = tracked
                .checked_add(entry.materialize_before(reader, remaining, cancel)?)
                .ok_or(TransactionError::Limit)?;
        }
        let owner = admission.identity.allocation_owner();
        let mut allocations = Vec::new();
        let mut keys = Vec::new();
        keys.try_reserve_exact(writes.len())?;
        keys.extend(writes.iter().map(|entry| &entry.root));
        keys.sort_unstable();
        keys.dedup();
        for key in keys {
            cancel.check()?;
            let base = roots.get(key).cloned().unwrap_or_else(|| {
                TreeRoot::new(
                    pin.root().store_id().clone(),
                    pin.root().database().clone(),
                    pin.root().page_size(),
                    LocalTreeRoot::empty(),
                )
            });
            let mut edit = reader.edit(&base, owner.clone(), EditLimits::default(), cancel)?;
            for entry in writes.iter().filter(|entry| &entry.root == key) {
                if let Some(bytes) = &entry.after {
                    match PrivateLeaf::new(base.page_size())
                        .insert(&entry.key, LeafValue::Inline(bytes))
                    {
                        Ok(()) => (),
                        Err(TreeError::PageFull) => {
                            let overflow = FrozenOverflow::create(
                                &base,
                                owner.clone(),
                                bytes,
                                OverflowWriteLimits::new(limits.maximum_bytes() as u64, 65536)?,
                                allocator,
                                cancel,
                            )?;
                            add_allocations(&mut allocations, overflow.allocated_pages())?;
                            if entry.before.is_some() {
                                edit.replace_overflow(&entry.key, &overflow, cancel)?;
                            } else {
                                edit.insert_overflow(&entry.key, &overflow, cancel)?;
                            }
                            continue;
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
                match (&entry.before, &entry.after) {
                    (None, Some(bytes)) => {
                        edit.insert(&entry.key, LeafValue::Inline(bytes), cancel)?
                    }
                    (Some(_), Some(bytes)) => {
                        edit.replace(&entry.key, LeafValue::Inline(bytes), cancel)?
                    }
                    (Some(_), None) => edit.remove(&entry.key, cancel)?,
                    (None, None) => return Err(TransactionError::Poisoned),
                }
            }
            let frozen = edit.freeze(allocator, cancel)?;
            add_allocations(&mut allocations, frozen.allocated_pages())?;
            roots.set(key.clone(), frozen.root().clone())?;
        }
        crate::validation::check_head(&permit, &expected, cancel)?;
        let expected_catalog = registry.root()?;
        let catalog = BranchCatalog::open(reader, &expected_catalog, cancel)?;
        let branch = admission.identity.branch();
        let selected = catalog.resolve(branch.database(), BranchSelector::Id(branch), cancel)?;
        if selected.head() != expected.head()
            || catalog.change_sequence(branch, cancel)? != expected.change_sequence()
        {
            return Err(TransactionError::StaleHead);
        }
        let write = registry.begin_write(
            &catalog,
            branch,
            owner.clone(),
            EditLimits::default(),
            cancel,
        )?;
        let revision = next_revision(expected.head().revision())?;
        let write = write.freeze_catalog(&roots, allocator, revision, cancel)?;
        add_allocations(&mut allocations, write.allocated_pages())?;
        let mut edit = catalog.edit(owner, EditLimits::default(), cancel)?;
        let head = edit.apply_write(write, cancel)?;
        for change in &decision_pin_changes {
            change.apply(&mut edit, cancel)?;
        }
        let catalog = edit.prepare(allocator, cancel)?;
        add_allocations(&mut allocations, catalog.allocated_pages())?;
        let prepared = PreparedTransaction {
            decision_pin_changes,
            lifecycle_commit,
            allocations,
            registry,
            permit,
            admission,
            pin,
            expected,
            expected_catalog,
            head,
            clock,
            roots,
            catalog,
            reads,
            writes,
        };
        prepared.recheck(cancel)?;
        Ok(prepared)
    }
}

pub(crate) fn add_allocations(
    target: &mut Vec<orven_core::page::PageId>,
    pages: &[orven_core::page::PageId],
) -> Result<(), TransactionError> {
    if target
        .len()
        .checked_add(pages.len())
        .is_none_or(|length| length > 65536)
    {
        return Err(TransactionError::Limit);
    }
    target.try_reserve(pages.len())?;
    target.extend_from_slice(pages);
    Ok(())
}
