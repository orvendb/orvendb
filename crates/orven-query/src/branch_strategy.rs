use crate::{
    BoundScript, ComposedDelta, ExecutionError, IncrementalOutput, PinnedCatalog, QueryBaseline,
    QueryExecutionLimits, QuerySemantics, QueryStrategy,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_tx::CommittedChanges;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeltaStrategyDecision {
    pub baseline_scanned_records: usize,
    pub observed_change_entries: usize,
    pub changed_records: usize,
    pub prefers_delta: bool,
}
impl QueryBaseline {
    pub fn delta_strategy(
        &self,
        changes: &ComposedDelta,
    ) -> Result<DeltaStrategyDecision, ExecutionError> {
        let units = changes.inspected_entries.max(changes.keys.len()) as u64;
        let prefers_delta = orven_speculation::DeltaCostPolicy::default()
            .prefers_delta(
                orven_speculation::ScanProgress {
                    rows: self.scanned as u64,
                    ..orven_speculation::ScanProgress::default()
                },
                units,
            )
            .map_err(|e| orven_core::Error::with_source(e.kind(), e))?;
        Ok(DeltaStrategyDecision {
            baseline_scanned_records: self.scanned,
            observed_change_entries: changes.inspected_entries,
            changed_records: changes.keys.len(),
            prefers_delta,
        })
    }
}
impl BoundScript<'_, '_> {
    pub fn evaluate_candidate<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        baseline: Option<&QueryBaseline>,
        changes: &[&CommittedChanges],
        semantics: QuerySemantics,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<IncrementalOutput, ExecutionError> {
        semantics.validate()?;
        match baseline {
            Some(baseline) => {
                self.execute_incremental(catalog, baseline, changes, semantics, limits, cancel)
            }
            None => Ok(IncrementalOutput {
                output: self.execute_query(catalog, limits, cancel)?,
                strategy: QueryStrategy::Direct("missing_baseline_cache"),
                changed_records: 0,
            }),
        }
    }
}
