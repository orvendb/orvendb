use crate::{
    BoundScript, ErrorCode, ExecutionError, PinnedCatalog, QueryExecutionLimits, QueryOutput,
    QueryRow, QueryStatistics, RelatedReadAuthorization, ValueType, execution_error::failure,
};
use orven_core::{
    cancellation::CancellationToken,
    page::PageReader,
    value::{DocumentValue as V, FieldValue},
};
use orven_tx::DocumentSnapshot;
#[derive(Clone, Copy)]
pub struct RelatedExecutionLimits {
    pub maximum_sources: usize,
    pub maximum_lookups: usize,
    pub maximum_links: usize,
    pub maximum_bytes: usize,
}
impl Default for RelatedExecutionLimits {
    fn default() -> Self {
        Self {
            maximum_sources: 256,
            maximum_lookups: 1024,
            maximum_links: 1024,
            maximum_bytes: 8_388_608,
        }
    }
}
impl RelatedExecutionLimits {
    pub(crate) fn validate(self) -> Result<(), ExecutionError> {
        if self.maximum_sources == 0
            || self.maximum_sources > 1000
            || self.maximum_lookups == 0
            || self.maximum_lookups > 65536
            || self.maximum_links == 0
            || self.maximum_links > 65536
            || self.maximum_bytes < 1024
            || self.maximum_bytes > 67_108_864
        {
            return Err(failure(ErrorCode::InvalidLimits));
        }
        Ok(())
    }
}
pub struct ReferenceLink {
    pub source_index: usize,
    pub reference: Option<orven_core::RecordReference>,
    pub target: Option<QueryRow>,
}
pub struct ReferenceTraversalOutput {
    pub source: QueryOutput,
    pub links: Vec<ReferenceLink>,
    pub statistics: QueryStatistics,
}
impl BoundScript<'_, '_> {
    pub fn execute_reference_traversal<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        field: &str,
        permit: &RelatedReadAuthorization,
        limits: QueryExecutionLimits,
        related: RelatedExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<ReferenceTraversalOutput, ExecutionError> {
        let start = std::time::Instant::now();
        let token = crate::query_deadline::window(limits, cancel)?;
        related.validate()?;
        self.require_related_query(catalog)?;
        permit.check_source(self, catalog)?;
        orven_document::check_field_name(field)?;
        let kind = catalog
            .schema()
            .and_then(|s| s.definition().fields().get(field))
            .map(|r| r.kind);
        if kind != Some(ValueType::Reference) {
            return Err(failure(ErrorCode::TypeMismatch));
        }
        if self.pagination(catalog.statement())?.limit as usize > related.maximum_sources {
            return Err(failure(ErrorCode::Limit));
        }
        let reader = catalog.reader().fork_reader();
        let pinned = catalog.with_reader(&reader);
        let source = self.execute_query(&pinned, limits, &token)?;
        let mut memory = crate::query_memory::QueryMemory::new(limits.maximum_memory_bytes);
        memory.set(
            crate::query_memory::MemoryClass::Result,
            crate::query_memory::rows_bytes(&source.rows)?,
        )?;
        let mut target_bytes = 0usize;
        let mut encoded = source.encoded_result_bytes;
        let mut lookups = 0usize;
        let mut links = Vec::new();
        for (source_index, row) in source.rows.iter().enumerate() {
            crate::lexer::check_cancel(&token, 0)?;
            if links.len() >= related.maximum_links {
                return Err(failure(ErrorCode::Limit));
            }
            let reference = match row.body.field(field) {
                FieldValue::Missing | FieldValue::Present(V::Null) => None,
                FieldValue::Present(V::Reference(reference)) => Some(reference.as_ref()),
                _ => return Err(failure(ErrorCode::TypeMismatch)),
            };
            let target = if let Some(reference) = reference {
                if reference.store() != pinned.root().store_id()
                    || reference.database() != pinned.root().database()
                {
                    return Err(
                        orven_core::Error::new(orven_core::ErrorKind::PermissionDenied).into(),
                    );
                }
                permit.check(self, &pinned, reference.collection())?;
                lookups += 1;
                if lookups > related.maximum_lookups {
                    return Err(failure(ErrorCode::Limit));
                }
                DocumentSnapshot::new(&reader, pinned.selection().pin())?
                    .document(
                        reference.collection(),
                        reference.record(),
                        orven_document::ValueLimits::default(),
                        &token,
                    )?
                    .map(crate::index_operator::query_row)
                    .transpose()?
            } else {
                None
            };
            if let Some(row) = &target {
                let size = orven_document::measure_value(
                    &row.body,
                    orven_document::ValueLimits::default(),
                )?;
                target_bytes = target_bytes
                    .saturating_add(size.estimated_memory_bytes)
                    .saturating_add(1024);
                encoded = encoded
                    .saturating_add(size.encoded_bytes)
                    .saturating_add(1024);
            }
            target_bytes = target_bytes.saturating_add(1024);
            encoded = encoded.saturating_add(512);
            if encoded > related.maximum_bytes.min(limits.maximum_response_bytes) {
                return Err(failure(ErrorCode::Limit));
            }
            memory.set(crate::query_memory::MemoryClass::Aggregate, target_bytes)?;
            links.try_reserve(1)?;
            links.push(ReferenceLink {
                source_index,
                reference: reference.cloned(),
                target,
            });
        }
        let mut statistics = source.statistics.clone();
        statistics.source_entries_examined =
            statistics.source_entries_examined.saturating_add(lookups);
        statistics.returned_rows = links.len();
        statistics.logical_page_read_requests = Some(
            statistics
                .logical_page_read_requests
                .unwrap_or(0)
                .saturating_add(reader.page_read_requests()),
        );
        statistics.logical_page_bytes_returned = Some(
            statistics
                .logical_page_bytes_returned
                .unwrap_or(0)
                .saturating_add(reader.page_bytes_returned()),
        );
        statistics.elapsed_micros = start.elapsed().as_micros();
        statistics.memory = memory.usage();
        statistics.memory.peak_charged_bytes = statistics
            .memory
            .peak_charged_bytes
            .max(source.memory.peak_charged_bytes);
        statistics.encoded_result_bytes = encoded;
        let mut output = ReferenceTraversalOutput {
            source,
            links,
            statistics,
        };
        output.statistics.encoded_result_bytes = output.write_canonical_result(
            std::io::sink(),
            related.maximum_bytes.min(limits.maximum_response_bytes),
            &token,
        )?;
        output.statistics.elapsed_micros = start.elapsed().as_micros();
        crate::query_deadline::finish(Ok(output), &token)
    }
}
