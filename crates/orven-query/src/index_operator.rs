use crate::{
    BoundScript, ErrorCode, ExecutionError, LogicalScan, PinnedCatalog, QueryPlan, QueryRow,
    execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_index::{IndexCursor, IndexError, IndexScanLimits, IndexSnapshot};
use orven_tx::{DocumentScanLimits, DocumentSnapshot};
pub struct IndexDocumentBatch {
    pub rows: Vec<QueryRow>,
    pub next: Option<IndexCursor>,
    pub examined: usize,
    pub memory_bytes: usize,
}
pub(crate) fn query_row(
    record: orven_document::StoredDocument,
) -> Result<QueryRow, ExecutionError> {
    let identity = record.identity().clone();
    let revision = record.revision();
    let schema = record.schema();
    let body = record
        .into_body()
        .ok_or(orven_document::DocumentError::Missing)?
        .into_value();
    Ok(QueryRow {
        lifecycle: None,
        identity,
        revision,
        schema,
        body,
    })
}
impl BoundScript<'_, '_> {
    pub fn scan_index_batch<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        cursor: Option<&IndexCursor>,
        limits: DocumentScanLimits,
        cancel: &CancellationToken,
    ) -> Result<IndexDocumentBatch, ExecutionError> {
        self.validate_plan(plan, catalog, cancel)?;
        limits.validate()?;
        let LogicalScan::Index { definition, bounds } = plan.scan()? else {
            return Err(failure(ErrorCode::InvalidArgument));
        };
        let indexes = IndexSnapshot::new(catalog.reader(), catalog.root());
        let documents = DocumentSnapshot::new(catalog.reader(), catalog.selection().pin())?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(limits.maximum_records)?;
        let mut next = cursor.cloned();
        let mut bytes = 0usize;
        let mut examined = 0;
        while examined < limits.maximum_records {
            crate::lexer::check_cancel(cancel, 0)?;
            let page = indexes
                .scan_bounded(
                    definition,
                    bounds,
                    IndexScanLimits {
                        maximum_entries: 1,
                        maximum_pages: limits.maximum_scan_pages,
                    },
                    next.as_ref(),
                    cancel,
                )
                .map_err(orven_tx::TransactionError::from)?;
            let Some(entry) = page.entries.into_iter().next() else {
                next = None;
                break;
            };
            let record = documents
                .document(
                    plan.collection(),
                    &entry.record,
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
                .ok_or(orven_tx::TransactionError::Index(IndexError::Mismatch))?;
            let values = definition
                .values_key(&record)
                .map_err(orven_tx::TransactionError::from)?
                .ok_or(orven_tx::TransactionError::Index(IndexError::Mismatch))?;
            if definition
                .entry_key(&values, &entry.record)
                .map_err(orven_tx::TransactionError::from)?
                != entry.key
            {
                return Err(orven_tx::TransactionError::Index(IndexError::Mismatch).into());
            }
            if !self.read_request(plan.statement())?.include_invalid
                && !documents
                    .lifecycle_status(
                        plan.collection(),
                        &entry.record,
                        catalog.lifecycle_time(),
                        cancel,
                    )?
                    .is_some_and(orven_tx::lifecycle::EffectiveValidity::is_active)
            {
                examined += 1;
                next = page.next;
                if next.is_none() || examined >= limits.maximum_records {
                    break;
                }
                continue;
            }
            let details = documents.lifecycle_inspection(
                plan.collection(),
                &entry.record,
                catalog.lifecycle_time(),
                cancel,
            )?;
            let detail_bytes = details
                .as_ref()
                .map(|v| {
                    orven_document::measure_value(v, orven_document::ValueLimits::default())
                        .map(|m| m.estimated_memory_bytes)
                })
                .transpose()?
                .unwrap_or(0);
            let size = record
                .body()
                .ok_or(orven_document::DocumentError::Missing)?
                .footprint()
                .estimated_memory_bytes
                .saturating_add(1024)
                .saturating_add(detail_bytes);
            if bytes.saturating_add(size) > limits.maximum_bytes {
                if rows.is_empty() {
                    return Err(failure(ErrorCode::Limit));
                }
                break;
            }
            bytes = bytes.saturating_add(size);
            examined += 1;
            let mut row = query_row(record)?;
            row.lifecycle = details;
            rows.push(row);
            next = page.next;
            if next.is_none() {
                break;
            }
        }
        Ok(IndexDocumentBatch {
            rows,
            next,
            examined,
            memory_bytes: bytes,
        })
    }
}
