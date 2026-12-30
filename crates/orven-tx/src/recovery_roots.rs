use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use orven_branch::{BranchCatalog, RootPinKind, RootRegistry};
use orven_catalog::CatalogRoots;
use orven_core::{
    Error, ErrorKind,
    cancellation::CancellationToken,
    page::{PageAddress, PageId, PageReader},
};
use orven_storage::{
    AllocatorSnapshot, AppendAllocator,
    tree::{AllocatorTreePages, TraversalLimits, TreeReader, TreeRoot},
};

use crate::{ReplayPlan, TransactionError};

#[derive(Clone, Copy, Debug)]
pub struct RecoveryLimits {
    pub maximum_pages: usize,
    pub maximum_reads: u64,
    pub maximum_roots: usize,
}
impl Default for RecoveryLimits {
    fn default() -> Self {
        Self {
            maximum_pages: 1_048_576,
            maximum_reads: 16_777_216,
            maximum_roots: 65_536,
        }
    }
}
impl RecoveryLimits {
    pub(crate) fn validate(self) -> Result<(), TransactionError> {
        if self.maximum_pages == 0
            || self.maximum_pages > 1_048_576
            || self.maximum_reads == 0
            || self.maximum_reads > 16_777_216
            || self.maximum_roots == 0
            || self.maximum_roots > 65_536
        {
            return Err(TransactionError::Limit);
        }
        Ok(())
    }
}

pub struct ValidatedRecovery {
    pub(crate) plan: ReplayPlan,
    pub(crate) registry: RootRegistry,
    pub(crate) pages: Vec<PageId>,
    pub(crate) reads: u64,
    pub(crate) watermark: AllocatorSnapshot,
    pub(crate) reusable: Vec<PageId>,
}
impl ValidatedRecovery {
    pub fn registry_root(&self) -> Result<TreeRoot, TransactionError> {
        Ok(self.registry.root()?)
    }
    pub fn allocator_watermark(&self) -> AllocatorSnapshot {
        self.watermark
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        self.plan.catalog_root()
    }
    pub fn validated_pages(&self) -> usize {
        self.pages.len()
    }
    pub fn page_reads(&self) -> u64 {
        self.reads
    }
}

struct CensusPages<'a, R: PageReader> {
    source: &'a R,
    context: &'a TreeRoot,
    pages: Mutex<HashMap<u64, PageId>>,
    reads: AtomicU64,
    limits: RecoveryLimits,
    watermark: AllocatorSnapshot,
}
impl<R: PageReader> PageReader for CensusPages<'_, R> {
    fn read_page(
        &self,
        address: &PageAddress,
        cancel: &CancellationToken,
    ) -> orven_core::Result<Arc<[u8]>> {
        cancel.check()?;
        if &address.store != self.context.store_id() || &address.database != self.context.database()
        {
            return Err(Error::new(ErrorKind::PermissionDenied));
        }
        if address.page.slot >= self.watermark.next_slot()
            || address.page.generation > self.watermark.last_generation()
        {
            return Err(Error::new(ErrorKind::Corruption));
        }
        self.reads
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |reads| {
                (reads < self.limits.maximum_reads).then_some(reads + 1)
            })
            .map_err(|_| Error::new(ErrorKind::ResourceExhausted))?;
        {
            let mut pages = self
                .pages
                .lock()
                .map_err(|_| Error::new(ErrorKind::Conflict))?;
            if let Some(previous) = pages.get(&address.page.slot) {
                if *previous != address.page {
                    return Err(Error::new(ErrorKind::Corruption));
                }
            } else {
                if pages.len() >= self.limits.maximum_pages {
                    return Err(Error::new(ErrorKind::ResourceExhausted));
                }
                pages
                    .try_reserve(1)
                    .map_err(|error| Error::with_source(ErrorKind::ResourceExhausted, error))?;
                pages.insert(address.page.slot, address.page);
            }
        }
        self.source.read_page(address, cancel)
    }
}

pub(crate) struct RootCensus {
    pub(crate) pages: Vec<PageId>,
    pub(crate) reads: u64,
}

pub(crate) fn census(
    allocator: &AppendAllocator<'_>,
    context: &TreeRoot,
    catalogs: &[TreeRoot],
    data: &[TreeRoot],
    limits: RecoveryLimits,
    cancel: &CancellationToken,
) -> Result<RootCensus, TransactionError> {
    limits.validate()?;
    cancel.check()?;
    if context.store_id() != allocator.store_id() {
        return Err(TransactionError::ScopeMismatch);
    }
    let watermark = allocator.snapshot().map_err(Error::from)?;
    let source = AllocatorTreePages::new(allocator, context.database().clone());
    let census = CensusPages {
        source: &source,
        context,
        pages: Mutex::new(HashMap::new()),
        reads: AtomicU64::new(0),
        limits,
        watermark,
    };
    let reader = TreeReader::new(
        &census,
        context.store_id().clone(),
        context.database().clone(),
        context.page_size(),
    );
    let mut pending = Vec::new();
    let mut seen = HashSet::new();
    let mut enqueue = |role: u8, root: &TreeRoot| -> Result<(), TransactionError> {
        if root.store_id() != context.store_id()
            || root.database() != context.database()
            || root.page_size() != context.page_size()
        {
            return Err(TransactionError::ScopeMismatch);
        }
        let key = (role, root.local().encode()?);
        if !seen.contains(&key) {
            if seen.len() >= limits.maximum_roots {
                return Err(TransactionError::Limit);
            }
            seen.try_reserve(1)?;
            pending.try_reserve(1)?;
            seen.insert(key);
            pending.push((role, root.clone()));
        }
        Ok(())
    };
    for root in catalogs {
        enqueue(0, root)?;
    }
    for root in data {
        enqueue(1, root)?;
    }
    let mut position = 0;
    while position < pending.len() {
        cancel.check()?;
        let (role, root) = pending
            .get(position)
            .ok_or(TransactionError::Poisoned)?
            .clone();
        position += 1;
        let validation = reader.validate_tree(
            &root,
            TraversalLimits::new(limits.maximum_pages as u64)?,
            cancel,
        )?;
        let mut discovered = Vec::new();
        if role == 0 {
            if validation.structure().logical_entries()
                > (limits.maximum_roots as u64).saturating_mul(8)
            {
                return Err(TransactionError::Limit);
            }
            let catalog = BranchCatalog::open(&reader, &root, cancel)?;
            let registry = RootRegistry::new(&catalog, cancel)?;
            let mut cursor = None;
            loop {
                let page = catalog.list(root.database(), 1024, cursor.as_ref(), cancel)?;
                if discovered.len() + page.entries().len() > limits.maximum_roots {
                    return Err(TransactionError::Limit);
                }
                discovered.try_reserve(page.entries().len())?;
                discovered.extend(
                    page.entries()
                        .iter()
                        .map(|entry| (1, entry.metadata().head().root().clone())),
                );
                cursor = page.next_cursor().cloned();
                if cursor.is_none() {
                    break;
                }
            }
            for reference in registry.references(root.database(), limits.maximum_roots, cancel)? {
                if discovered.len() + 2 > limits.maximum_roots {
                    return Err(TransactionError::Limit);
                }
                discovered.try_reserve(2)?;
                discovered.push((0, reference.catalog_root().clone()));
                if reference.kind() != RootPinKind::Catalog {
                    discovered.push((1, reference.root().clone()));
                }
            }
        } else if role == 1 {
            let roots = CatalogRoots::load(&reader, &root, cancel)?;
            for (_, child) in roots.entries() {
                if discovered.len() >= limits.maximum_roots {
                    return Err(TransactionError::Limit);
                }
                discovered.try_reserve(1)?;
                discovered.push((2, child.clone()));
            }
        }
        for (role, root) in discovered {
            if root.store_id() != context.store_id()
                || root.database() != context.database()
                || root.page_size() != context.page_size()
            {
                return Err(TransactionError::ScopeMismatch);
            }
            let key = (role, root.local().encode()?);
            if !seen.contains(&key) {
                if seen.len() >= limits.maximum_roots {
                    return Err(TransactionError::Limit);
                }
                seen.try_reserve(1)?;
                pending.try_reserve(1)?;
                seen.insert(key);
                pending.push((role, root));
            }
        }
    }
    if allocator.snapshot().map_err(Error::from)? != watermark {
        return Err(TransactionError::StaleHead);
    }
    let reads = census.reads.load(Ordering::Relaxed);
    let map = census
        .pages
        .into_inner()
        .map_err(|_| TransactionError::Poisoned)?;
    let mut pages = Vec::new();
    pages.try_reserve_exact(map.len())?;
    pages.extend(map.into_values());
    pages.sort_unstable_by_key(|page| page.slot);
    Ok(RootCensus { pages, reads })
}

impl ReplayPlan {
    pub fn validate_roots(
        self,
        allocator: &AppendAllocator<'_>,
        limits: RecoveryLimits,
        cancel: &CancellationToken,
    ) -> Result<ValidatedRecovery, TransactionError> {
        let watermark = allocator.snapshot().map_err(Error::from)?;
        let marked = census(
            allocator,
            &self.catalog,
            &self.retained,
            &[],
            limits,
            cancel,
        )?;
        let source = AllocatorTreePages::new(allocator, self.catalog.database().clone());
        let reader = TreeReader::new(
            &source,
            self.catalog.store_id().clone(),
            self.catalog.database().clone(),
            self.catalog.page_size(),
        );
        let catalog = BranchCatalog::open(&reader, &self.catalog, cancel)?;
        let registry = RootRegistry::new(&catalog, cancel)?;
        if allocator.snapshot().map_err(Error::from)? != watermark {
            return Err(TransactionError::StaleHead);
        }
        let reusable = allocator.reusable_pages().map_err(Error::from)?;
        if marked.pages.iter().any(|page| {
            reusable
                .binary_search_by_key(&page.slot, |id| id.slot)
                .is_ok()
        }) {
            return Err(crate::journal::JournalError::Corruption.into());
        }
        Ok(ValidatedRecovery {
            reusable,
            plan: self,
            registry,
            pages: marked.pages,
            reads: marked.reads,
            watermark,
        })
    }
}
