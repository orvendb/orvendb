use crate::{
    BoundScript, ErrorCode, ExecutionError, PinnedCatalog, QueryPlan, QueryRow, RecordContext,
    RecordMetadata, execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
impl BoundScript<'_, '_> {
    pub fn filter_batch<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        rows: Vec<QueryRow>,
        cancel: &CancellationToken,
    ) -> Result<Vec<QueryRow>, ExecutionError> {
        self.validate_plan(plan, catalog, cancel)?;
        self.check_batch(plan, &rows, cancel)?;
        let filter = self.read_request(plan.statement())?.filter;
        let mut output = Vec::new();
        output.try_reserve_exact(rows.len())?;
        for row in rows {
            crate::lexer::check_cancel(cancel, 0)?;
            let metadata = RecordMetadata::new(row.identity.record().clone(), row.revision)
                .with_lifecycle(row.lifecycle.as_ref());
            let context = RecordContext::new(&row.body, &metadata, self.parameters(), cancel)?;
            if filter
                .map(|f| f.matches(self.script.arena(), &context, cancel))
                .transpose()?
                .unwrap_or(true)
            {
                output.push(row);
            }
        }
        Ok(output)
    }
    pub(crate) fn check_batch(
        &self,
        plan: &QueryPlan,
        rows: &[QueryRow],
        cancel: &CancellationToken,
    ) -> Result<usize, ExecutionError> {
        if rows.len() > 256 {
            return Err(failure(ErrorCode::Limit));
        }
        let mut bytes = 0usize;
        for row in rows {
            crate::lexer::check_cancel(cancel, 0)?;
            if row.identity.store() != plan.branch().store_id()
                || row.identity.database() != plan.branch().database()
                || row.identity.collection() != plan.collection()
            {
                return Err(failure(ErrorCode::TransactionScope));
            }
            bytes = bytes
                .saturating_add(
                    orven_document::measure_value(
                        &row.body,
                        orven_document::ValueLimits::default(),
                    )?
                    .estimated_memory_bytes,
                )
                .saturating_add(1024)
                .saturating_add(crate::query_memory::lifecycle_bytes(row)?);
            if bytes > 16_777_216 {
                return Err(failure(ErrorCode::Limit));
            }
        }
        Ok(bytes)
    }
}
