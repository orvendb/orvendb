use crate::{
    BoundScript, ErrorCode, ExecutionError, LogicalScan, PinnedCatalog, QueryPlan,
    execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_tx::{DocumentScanBatch, DocumentScanCursor, DocumentScanLimits, DocumentSnapshot};
impl BoundScript<'_, '_> {
    pub fn scan_collection_batch<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        cursor: Option<&DocumentScanCursor>,
        limits: DocumentScanLimits,
        cancel: &CancellationToken,
    ) -> Result<DocumentScanBatch, ExecutionError> {
        self.validate_plan(plan, catalog, cancel)?;
        if !matches!(plan.scan()?, LogicalScan::Collection { .. }) {
            return Err(failure(ErrorCode::InvalidArgument));
        }
        let snapshot = DocumentSnapshot::new(catalog.reader(), catalog.selection().pin())?;
        Ok(if self.read_request(plan.statement())?.include_invalid {
            snapshot.scan_documents(
                plan.collection(),
                cursor,
                limits,
                orven_document::ValueLimits::default(),
                cancel,
            )?
        } else {
            snapshot.scan_effective_documents(
                plan.collection(),
                catalog.lifecycle_time(),
                cursor,
                limits,
                orven_document::ValueLimits::default(),
                cancel,
            )?
        })
    }
}
