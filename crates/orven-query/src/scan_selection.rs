use crate::{
    BoundScript, ErrorCode, ExecutionError, LogicalOperator, LogicalScan, PinnedCatalog, QueryPlan,
    execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
impl BoundScript<'_, '_> {
    pub fn plan_query<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<QueryPlan, ExecutionError> {
        let mut plan = self.logical_plan(catalog, cancel)?;
        let estimates = self.cost_estimates(catalog, cancel)?;
        let mut best = estimates.collection.estimated_work;
        plan.selection_reason = "collection_preferred_or_unknown_statistics";
        for candidate in estimates.indexes.iter().filter(|_| {
            self.read_request(catalog.statement())
                .is_ok_and(|r| r.aggregates.is_empty())
        }) {
            if let (Some(bounds), Some(cost), Some(current)) = (
                &candidate.candidate.bounds,
                candidate.cost.as_ref().and_then(|c| c.estimated_work),
                best,
            ) && cost < current
            {
                let node = plan
                    .operators
                    .first_mut()
                    .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
                *node = LogicalOperator::Scan(LogicalScan::Index {
                    definition: candidate.candidate.definition.clone(),
                    bounds: bounds.clone(),
                });
                best = Some(cost);
                plan.selection_reason = "compatible_index_lower_estimated_work";
            }
        }
        if matches!(plan.scan()?, LogicalScan::Index { .. }) {
            for operator in &mut plan.operators {
                if let LogicalOperator::Limit(limit) = operator {
                    limit.scan_row_bound = None;
                }
            }
        }
        if !self
            .read_request(catalog.statement())?
            .aggregates
            .is_empty()
        {
            plan.selection_reason = "canonical_aggregate_collection_order";
        }
        let bytes = estimates
            .indexes
            .iter()
            .map(|c| {
                c.candidate.definition.memory_bytes()
                    + c.candidate.bounds.as_ref().map_or(0, |b| b.memory_bytes())
                    + 1024
            })
            .sum::<usize>();
        self.script
            .arena()
            .budget
            .charge(bytes, crate::Span::at(0, 0))?;
        plan.estimates = Some(estimates);
        self.validate_plan(&plan, catalog, cancel)?;
        Ok(plan)
    }
}
