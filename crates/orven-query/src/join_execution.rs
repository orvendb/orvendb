use crate::{
    BoundScript, ErrorCode, ExecutionError, PinnedCatalog, QueryExecutionLimits, QueryOutput,
    QueryRow, QueryStatistics, RelatedExecutionLimits, RelatedReadAuthorization, ValueType,
    execution_error::failure,
};
use orven_core::{
    CollectionId,
    cancellation::CancellationToken,
    page::PageReader,
    value::{DocumentValue as V, FieldValue},
};
use orven_tx::{DocumentScanLimits, DocumentSnapshot};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinKind {
    Inner,
    Left,
}
pub struct JoinRequest<'a> {
    pub target: &'a CollectionId,
    pub source_field: &'a str,
    pub target_field: &'a str,
    pub kind: JoinKind,
}
#[derive(Clone, Copy)]
pub struct JoinExecutionLimits {
    pub related: RelatedExecutionLimits,
    pub maximum_target_records: usize,
    pub maximum_fanout: usize,
}
impl Default for JoinExecutionLimits {
    fn default() -> Self {
        Self {
            related: RelatedExecutionLimits::default(),
            maximum_target_records: 4096,
            maximum_fanout: 32,
        }
    }
}
pub struct JoinPair {
    pub source_index: usize,
    pub target_index: Option<usize>,
}
pub struct JoinOutput {
    pub source: QueryOutput,
    pub targets: Vec<QueryRow>,
    pub pairs: Vec<JoinPair>,
    pub target_records_examined: usize,
    pub key_lookups: usize,
    pub statistics: QueryStatistics,
}
fn key(row: &QueryRow, field: &str, kind: ValueType) -> Result<Option<Vec<u8>>, ExecutionError> {
    match row.body.field(field) {
        FieldValue::Missing | FieldValue::Present(V::Null) => Ok(None),
        FieldValue::Present(value) => {
            if crate::value_type(value) != Some(kind) {
                return Err(failure(ErrorCode::TypeMismatch));
            }
            Ok(Some(orven_document::encode_value(
                value,
                orven_document::ValueLimits::default(),
            )?))
        }
    }
}
impl BoundScript<'_, '_> {
    pub fn execute_join<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        request: JoinRequest<'_>,
        permit: &RelatedReadAuthorization,
        limits: QueryExecutionLimits,
        join: JoinExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<JoinOutput, ExecutionError> {
        let start = std::time::Instant::now();
        let token = crate::query_deadline::window(limits, cancel)?;
        join.related.validate()?;
        self.require_related_query(catalog)?;
        permit.check_source(self, catalog)?;
        permit.check(self, catalog, request.target)?;
        if join.maximum_target_records == 0
            || join.maximum_target_records > 65536
            || join.maximum_fanout == 0
            || join.maximum_fanout > 1024
        {
            return Err(failure(ErrorCode::InvalidLimits));
        }
        if self.pagination(catalog.statement())?.limit as usize > join.related.maximum_sources {
            return Err(failure(ErrorCode::Limit));
        }
        for name in [request.source_field, request.target_field] {
            orven_document::check_field_name(name)?;
        }
        let reader = catalog.reader().fork_reader();
        let pinned = catalog.with_reader(&reader);
        let snapshot = DocumentSnapshot::new(&reader, pinned.selection().pin())?;
        let target_schema = snapshot
            .active_schema(request.target, &token)?
            .ok_or_else(|| failure(ErrorCode::TypeMismatch))?;
        let source_kind = pinned
            .schema()
            .and_then(|s| s.definition().fields().get(request.source_field))
            .map(|r| r.kind)
            .ok_or_else(|| failure(ErrorCode::TypeMismatch))?;
        let target_kind = target_schema
            .definition()
            .fields()
            .get(request.target_field)
            .map(|r| r.kind);
        if target_kind != Some(source_kind)
            || matches!(
                source_kind,
                ValueType::Any | ValueType::Object | ValueType::Array
            )
        {
            return Err(failure(ErrorCode::TypeMismatch));
        }
        let source = self.execute_query(&pinned, limits, &token)?;
        let mut memory = crate::query_memory::QueryMemory::new(limits.maximum_memory_bytes);
        memory.set(
            crate::query_memory::MemoryClass::Result,
            crate::query_memory::rows_bytes(&source.rows)?,
        )?;
        let mut cursor = None;
        let mut targets = Vec::new();
        let mut index = BTreeMap::<Vec<u8>, Vec<usize>>::new();
        let mut examined = 0usize;
        let mut visible = 0usize;
        let mut charged = 0usize;
        loop {
            let remaining = limits
                .maximum_scanned_records
                .saturating_sub(source.scanned_records)
                .saturating_sub(examined)
                .min(join.related.maximum_lookups.saturating_sub(examined));
            if remaining == 0 {
                return Err(failure(ErrorCode::Limit));
            }
            let batch = snapshot.scan_effective_documents(
                request.target,
                pinned.lifecycle_time(),
                cursor.as_ref(),
                DocumentScanLimits {
                    maximum_records: limits.batch_records.min(remaining),
                    maximum_bytes: limits.batch_bytes.min(memory.available()),
                    maximum_scan_pages: 65536,
                },
                orven_document::ValueLimits::default(),
                &token,
            )?;
            examined = examined.saturating_add(batch.examined);
            visible = visible.saturating_add(batch.records.len());
            if visible > join.maximum_target_records {
                return Err(failure(ErrorCode::Limit));
            }
            memory.set(crate::query_memory::MemoryClass::Batch, batch.memory_bytes)?;
            for record in batch.records {
                crate::lexer::check_cancel(&token, 0)?;
                let row = crate::index_operator::query_row(record)?;
                if let Some(key) = key(&row, request.target_field, source_kind)? {
                    let bucket = index.entry(key.clone()).or_default();
                    if bucket.len() >= join.maximum_fanout {
                        return Err(failure(ErrorCode::Limit));
                    }
                    charged = charged
                        .saturating_add(crate::query_memory::rows_bytes(std::slice::from_ref(
                            &row,
                        ))?)
                        .saturating_add(key.len())
                        .saturating_add(256);
                    memory.set(crate::query_memory::MemoryClass::Sort, charged)?;
                    bucket.try_reserve(1)?;
                    bucket.push(targets.len());
                    targets.try_reserve(1)?;
                    targets.push(row);
                }
            }
            memory.set(crate::query_memory::MemoryClass::Batch, 0)?;
            cursor = batch.next;
            if cursor.is_none() {
                break;
            }
        }
        let mut pairs = Vec::new();
        let mut key_lookups = 0usize;
        for (source_index, row) in source.rows.iter().enumerate() {
            crate::lexer::check_cancel(&token, 0)?;
            let key = key(row, request.source_field, source_kind)?;
            key_lookups += 1;
            let matches = key.as_ref().and_then(|k| index.get(k));
            if let Some(matches) = matches {
                for target in matches {
                    push_pair(
                        &mut pairs,
                        JoinPair {
                            source_index,
                            target_index: Some(*target),
                        },
                        join.related.maximum_links,
                    )?;
                }
            } else if request.kind == JoinKind::Left {
                push_pair(
                    &mut pairs,
                    JoinPair {
                        source_index,
                        target_index: None,
                    },
                    join.related.maximum_links,
                )?;
            }
            memory.set(
                crate::query_memory::MemoryClass::Aggregate,
                pairs.len().saturating_mul(256),
            )?;
        }
        let used = pairs
            .iter()
            .filter_map(|p| p.target_index)
            .collect::<BTreeSet<_>>();
        memory.set(
            crate::query_memory::MemoryClass::Batch,
            targets.len().saturating_mul(512),
        )?;
        let mut mapped = Vec::new();
        mapped.try_reserve_exact(targets.len())?;
        mapped.resize(targets.len(), None);
        let mut retained = Vec::new();
        for (old, row) in targets.into_iter().enumerate() {
            if used.contains(&old) {
                *mapped
                    .get_mut(old)
                    .ok_or_else(|| failure(ErrorCode::InvalidArgument))? = Some(retained.len());
                retained.try_reserve(1)?;
                retained.push(row);
            }
        }
        for pair in &mut pairs {
            if let Some(index) = pair.target_index {
                pair.target_index = Some(
                    mapped
                        .get(index)
                        .copied()
                        .flatten()
                        .ok_or_else(|| failure(ErrorCode::InvalidArgument))?,
                );
            }
        }
        let mut statistics = source.statistics.clone();
        statistics.source_entries_examined =
            statistics.source_entries_examined.saturating_add(examined);
        statistics.returned_rows = pairs.len();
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
        statistics.memory = memory.usage();
        statistics.memory.peak_charged_bytes = statistics
            .memory
            .peak_charged_bytes
            .max(source.memory.peak_charged_bytes);
        let mut output = JoinOutput {
            source,
            targets: retained,
            pairs,
            target_records_examined: examined,
            key_lookups,
            statistics,
        };
        output.statistics.encoded_result_bytes = output.write_canonical_result(
            std::io::sink(),
            join.related
                .maximum_bytes
                .min(limits.maximum_response_bytes),
            &token,
        )?;
        output.statistics.elapsed_micros = start.elapsed().as_micros();
        crate::query_deadline::finish(Ok(output), &token)
    }
}
fn push_pair(
    pairs: &mut Vec<JoinPair>,
    pair: JoinPair,
    maximum: usize,
) -> Result<(), ExecutionError> {
    if pairs.len() >= maximum {
        return Err(failure(ErrorCode::Limit));
    }
    pairs.try_reserve(1)?;
    pairs.push(pair);
    Ok(())
}
