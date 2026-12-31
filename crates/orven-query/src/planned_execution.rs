use crate::{
    BoundScript, ErrorCode, ExecutionError, PinnedCatalog, QueryExecutionLimits, QueryOutput,
    QueryPlan, execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
impl BoundScript<'_, '_> {
    pub fn execute_prepared_plan<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<QueryOutput, ExecutionError> {
        self.require_read_execution(catalog)?;
        self.execute_physical(plan, catalog, limits, cancel)
    }
    pub(crate) fn require_read_execution<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
    ) -> Result<(), ExecutionError> {
        catalog.check(self, catalog.statement())?;
        if !self
            .script
            .statements()
            .get(catalog.statement() - 1)
            .is_some_and(|s| s.operation() == crate::Operation::DocumentRead && s.using().is_none())
        {
            return Err(failure(ErrorCode::ExecutionUnsupported));
        }
        Ok(())
    }
    pub(crate) fn execute_physical<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<QueryOutput, ExecutionError> {
        let start = std::time::Instant::now();
        let token = crate::query_deadline::window(limits, cancel)?;
        let reader = catalog.reader().fork_reader();
        let pinned = catalog.with_reader(&reader);
        self.validate_plan(plan, &pinned, &token)?;
        let result = self.run_query(plan, &pinned, &mut None, limits, &token);
        let mut output = crate::query_deadline::finish(result, &token)?;
        output.bound_result(limits.maximum_response_bytes, &token)?;
        output.finish_statistics(
            start,
            Some((reader.page_read_requests(), reader.page_bytes_returned())),
        );
        crate::query_deadline::finish(Ok(output), &token)
    }
}
