use crate::{BoundScript, ExecutionError, IndexCandidate, PinnedCatalog};
use orven_catalog::CatalogRoots;
use orven_core::{ErrorKind, cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{TraversalLimits, TreeRoot, TreeStatistics};
use serde::Serialize;
#[derive(Clone, Serialize)]
pub struct AccessCost {
    pub raw_entries: Option<u64>,
    pub matching_lower: u64,
    pub matching_upper: Option<u64>,
    pub matching_exact: bool,
    pub estimated_work: Option<u64>,
    pub statistics_complete: bool,
}
pub struct IndexAccessCost {
    pub candidate: IndexCandidate,
    pub cost: Option<AccessCost>,
}
pub struct CostEstimates {
    pub collection: AccessCost,
    pub indexes: Vec<IndexAccessCost>,
}
fn statistics<R: PageReader + ?Sized>(
    catalog: &PinnedCatalog<'_, '_, R>,
    root: &TreeRoot,
    cancel: &CancellationToken,
) -> Result<Option<TreeStatistics>, ExecutionError> {
    match catalog.reader().tree_statistics(
        root,
        TraversalLimits::new(4096).map_err(orven_tx::TransactionError::from)?,
        cancel,
    ) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == ErrorKind::ResourceExhausted => Ok(None),
        Err(e) => Err(orven_tx::TransactionError::from(e).into()),
    }
}
impl BoundScript<'_, '_> {
    pub fn cost_estimates<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<CostEstimates, ExecutionError> {
        catalog.check(self, catalog.statement())?;
        let metadata = catalog
            .collection()
            .ok_or(orven_catalog::CatalogError::Missing)?;
        let root = CatalogRoots::lookup(
            catalog.reader(),
            catalog.root(),
            &metadata.data_root_key()?,
            cancel,
        )?
        .ok_or(orven_catalog::CatalogError::Missing)?;
        let stats = statistics(catalog, &root, cancel)?;
        let entries = stats.map(|s| s.logical_entries());
        let collection = AccessCost {
            raw_entries: entries,
            matching_lower: 0,
            matching_upper: entries,
            matching_exact: false,
            estimated_work: stats.map(|s| s.logical_entries().saturating_add(s.tree_pages())),
            statistics_complete: stats.is_some(),
        };
        let mut indexes = Vec::new();
        let snapshot = orven_index::IndexSnapshot::new(catalog.reader(), catalog.root());
        for candidate in self.index_candidates(catalog, cancel)? {
            crate::lexer::check_cancel(cancel, 0)?;
            let cost = if let Some(bounds) = &candidate.bounds {
                let root = snapshot
                    .checked_root(&candidate.definition, cancel)
                    .map_err(orven_tx::TransactionError::from)?;
                let index_stats = statistics(catalog, &root, cancel)?;
                let page = snapshot
                    .scan(&candidate.definition, bounds, 64, None, cancel)
                    .map_err(orven_tx::TransactionError::from)?;
                let lower = page.entries.len() as u64;
                let exact = page.next.is_none();
                let upper = if exact {
                    Some(lower)
                } else {
                    index_stats.map(|s| s.logical_entries())
                };
                let work = match (upper, stats, index_stats) {
                    (Some(rows), Some(data), Some(index)) => Some(
                        rows.saturating_mul(u64::from(data.depth()) + 2)
                            .saturating_add(index.tree_pages()),
                    ),
                    _ => None,
                };
                Some(AccessCost {
                    raw_entries: index_stats.map(|s| s.logical_entries()),
                    matching_lower: lower,
                    matching_upper: upper,
                    matching_exact: exact,
                    estimated_work: work,
                    statistics_complete: index_stats.is_some() && stats.is_some(),
                })
            } else {
                None
            };
            indexes.try_reserve(1)?;
            indexes.push(IndexAccessCost { candidate, cost });
        }
        Ok(CostEstimates {
            collection,
            indexes,
        })
    }
}
