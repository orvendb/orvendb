use orven_branch::{BranchCounters, RootRegistry};
use orven_catalog::CatalogRoots;
use orven_core::page::PageReader;
use orven_storage::tree::{PageSharing, TraversalLimits, TreeReader};

use crate::{
    BaselineSnapshot, CpuExecutor, ExecutionError, ReferenceError, ResultAttribution, ScopeLoad,
    WorkDescriptor,
};

#[derive(Clone, Copy, Debug)]
pub struct ResourceInspectionLimits {
    pub maximum_page_reads: u64,
    pub maximum_bytes: usize,
}
impl Default for ResourceInspectionLimits {
    fn default() -> Self {
        Self {
            maximum_page_reads: 65536,
            maximum_bytes: 16_777_216,
        }
    }
}
pub struct BranchResourceReport {
    pub branch: orven_branch::BranchIdentity,
    pub root: orven_storage::tree::TreeRoot,
    pub retained: BranchCounters,
    pub branch_jobs: ScopeLoad,
    pub database_jobs: ScopeLoad,
    pub collection_pages: PageSharing,
    pub changed_collection_pages: u64,
    pub changed_collection_bytes: u64,
    pub inspection_page_reads: u64,
}
impl BranchResourceReport {
    pub fn matches_result(&self, attribution: &ResultAttribution) -> bool {
        &self.branch == attribution.branch() && &self.root == attribution.root()
    }
}
pub fn inspect_branch_resources<R: PageReader + ?Sized>(
    reader: &TreeReader<'_, R>,
    registry: &RootRegistry,
    executor: &CpuExecutor,
    baseline: &BaselineSnapshot,
    candidate: &WorkDescriptor,
    limits: ResourceInspectionLimits,
) -> Result<BranchResourceReport, ReferenceError> {
    if !(256..=1_048_576).contains(&limits.maximum_page_reads)
        || !(65536..=1_073_741_824).contains(&limits.maximum_bytes)
    {
        return Err(ReferenceError::Limit);
    }
    if baseline.root().store_id() != candidate.root().store_id()
        || baseline.root().database() != candidate.root().database()
    {
        return Err(ReferenceError::Scope);
    }
    let cancellation = candidate.cancellation();
    cancellation.check()?;
    let before = reader.page_read_requests();
    let base = CatalogRoots::lookup(
        reader,
        baseline.root(),
        baseline.query().collection(),
        cancellation,
    )?
    .ok_or(ReferenceError::Scope)?;
    let target = CatalogRoots::lookup(
        reader,
        candidate.root(),
        baseline.query().collection(),
        cancellation,
    )?
    .ok_or(ReferenceError::Scope)?;
    let lookup_reads = reader.page_read_requests().saturating_sub(before);
    let available = limits
        .maximum_page_reads
        .checked_sub(lookup_reads)
        .filter(|pages| *pages > 0)
        .ok_or(ReferenceError::Limit)?;
    let maximum_pages = available.min((limits.maximum_bytes / 1024) as u64);
    let collection_pages = reader.inspect_shared(
        &base,
        &target,
        TraversalLimits::new(maximum_pages)?,
        cancellation,
    )?;
    let changed_collection_pages = collection_pages.right_only_pages();
    let changed_collection_bytes = changed_collection_pages
        .checked_mul(candidate.root().page_size().bytes())
        .ok_or(ReferenceError::Limit)?;
    let branch = candidate.branch();
    let retained = registry
        .counters(branch.database(), cancellation)
        .map_err(ExecutionError::from)?;
    let branch_jobs = executor.branch_load(branch)?;
    let database_jobs = executor.database_load(branch.store_id(), branch.database())?;
    Ok(BranchResourceReport {
        branch: branch.clone(),
        root: candidate.root().clone(),
        retained,
        branch_jobs,
        database_jobs,
        collection_pages,
        changed_collection_pages,
        changed_collection_bytes,
        inspection_page_reads: reader.page_read_requests().saturating_sub(before),
    })
}
