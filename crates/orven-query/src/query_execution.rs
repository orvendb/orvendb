use crate::query_memory::{MemoryClass, QueryMemory, rows_bytes};
use crate::{
    BoundScript, ErrorCode, ExecutionError, LogicalOperator, LogicalScan, PinnedCatalog, QueryPlan,
    QueryRow, execution_error::failure, index_operator::query_row,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_tx::{DocumentScanLimits, Transaction};
#[derive(Clone, Copy)]
pub struct QueryExecutionLimits {
    pub maximum_response_bytes: usize,
    pub maximum_memory_bytes: usize,
    pub timeout_millis: u64,
    pub maximum_groups: usize,
    pub maximum_group_bytes: usize,
    pub batch_records: usize,
    pub batch_bytes: usize,
    pub maximum_scanned_records: usize,
    pub maximum_sort_rows: usize,
    pub maximum_sort_bytes: usize,
    pub maximum_result_bytes: usize,
}
impl Default for QueryExecutionLimits {
    fn default() -> Self {
        Self {
            maximum_response_bytes: 16_777_216,
            maximum_memory_bytes: 67_108_864,
            timeout_millis: 30_000,
            maximum_groups: 1024,
            maximum_group_bytes: 16_777_216,
            batch_records: 64,
            batch_bytes: 4_194_304,
            maximum_scanned_records: 65536,
            maximum_sort_rows: 10000,
            maximum_sort_bytes: 16_777_216,
            maximum_result_bytes: 16_777_216,
        }
    }
}
impl QueryExecutionLimits {
    pub fn validate(self) -> Result<(), ExecutionError> {
        if self.maximum_response_bytes == 0
            || self.maximum_response_bytes > 67_108_864
            || self.maximum_memory_bytes < 1024
            || self.maximum_memory_bytes > 268_435_456
            || self.timeout_millis == 0
            || self.timeout_millis > 600_000
            || self.maximum_groups == 0
            || self.maximum_groups > 65536
            || self.maximum_group_bytes < 1024
            || self.maximum_group_bytes > 67_108_864
            || self.batch_records == 0
            || self.batch_records > 256
            || self.batch_bytes < 1024
            || self.batch_bytes > 16_777_216
            || self.maximum_scanned_records == 0
            || self.maximum_scanned_records > 1_000_000
            || self.maximum_sort_rows == 0
            || self.maximum_sort_rows > 65536
            || self.maximum_sort_bytes < 1024
            || self.maximum_sort_bytes > 67_108_864
            || self.maximum_result_bytes < 1024
            || self.maximum_result_bytes > 67_108_864
        {
            return Err(failure(ErrorCode::Limit));
        }
        Ok(())
    }
}
pub struct QueryOutput {
    pub statistics: crate::QueryStatistics,
    pub encoded_result_bytes: usize,
    pub memory: crate::QueryMemoryUsage,
    pub aggregate_sums: Vec<Option<orven_core::value::DocumentValue>>,
    pub aggregate_counts: Vec<u64>,
    pub matched_records: u64,
    pub aggregate: Option<orven_core::value::DocumentValue>,
    pub next: Option<crate::QueryCursor>,
    pub rows: Vec<QueryRow>,
    pub scanned_records: usize,
}
impl BoundScript<'_, '_> {
    pub fn execute_query<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<QueryOutput, ExecutionError> {
        self.execute_query_in(catalog, None, limits, cancel)
    }
    pub(crate) fn execute_query_in<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        transaction: Option<&mut Transaction<'_, '_, R>>,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<QueryOutput, ExecutionError> {
        let start = std::time::Instant::now();
        let token = crate::query_deadline::window(limits, cancel)?;
        let counted = catalog.reader().fork_reader();
        let pinned = catalog.with_reader(&counted);
        let transactional = transaction.is_some();
        let mut output = crate::query_deadline::finish(
            self.execute_query_bounded(&pinned, transaction, limits, &token),
            &token,
        )?;
        output.bound_result(limits.maximum_response_bytes, &token)?;
        output.finish_statistics(
            start,
            (!transactional)
                .then_some((counted.page_read_requests(), counted.page_bytes_returned())),
        );
        crate::query_deadline::finish(Ok(output), &token)
    }
    fn execute_query_bounded<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        mut transaction: Option<&mut Transaction<'_, '_, R>>,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<QueryOutput, ExecutionError> {
        limits.validate()?;
        if matches!(
            self.script
                .statements()
                .get(catalog.statement() - 1)
                .map(|s| s.parsed()),
            Some(crate::ParsedOperation::DocumentExplain(_))
        ) {
            return Err(failure(ErrorCode::ExecutionUnsupported));
        }
        if transaction.is_none()
            && self
                .script
                .statements()
                .get(catalog.statement() - 1)
                .is_some_and(|s| s.using().is_some())
        {
            return Err(failure(ErrorCode::InvalidTransactionHandle));
        }
        if let Some(tx) = transaction.as_deref() {
            catalog.check_transaction(tx)?;
        }
        let plan = if transaction.is_some() {
            self.logical_plan(catalog, cancel)?
        } else {
            self.plan_query(catalog, cancel)?
        };
        let read = self.read_request(plan.statement())?;
        if read.cursor.is_some() && transaction.is_some() {
            return Err(failure(ErrorCode::ExecutionUnsupported));
        }
        self.run_query(&plan, catalog, &mut transaction, limits, cancel)
    }
    pub(crate) fn run_query<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        transaction: &mut Option<&mut Transaction<'_, '_, R>>,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<QueryOutput, ExecutionError> {
        let mut memory = QueryMemory::new(limits.maximum_memory_bytes);
        let pagination = self.pagination(plan.statement())?;
        let specs = &self.read_request(plan.statement())?.aggregates;
        let mut aggregate = crate::aggregate_execution::AggregateAccumulator::new(
            specs,
            limits.maximum_sort_bytes.min(limits.maximum_memory_bytes),
        )?;
        let keys = &self.read_request(plan.statement())?.group_by;
        let mut groups = crate::group_execution::GroupAccumulator::new(
            limits.maximum_groups,
            limits.maximum_group_bytes.min(limits.maximum_memory_bytes),
        );
        memory.set(MemoryClass::Aggregate, aggregate.memory_bytes())?;
        let page_mode = self.read_request(plan.statement())?.cursor.is_some();
        let context = if page_mode {
            Some(self.cursor_context(plan, catalog, cancel)?)
        } else {
            None
        };
        let rank = match &context {
            Some(context) => self.cursor_rank(plan, context, cancel)?,
            None => 0,
        };
        let offset = pagination
            .offset
            .checked_add(rank)
            .ok_or_else(|| failure(ErrorCode::Limit))?;
        let mut collection_cursor = None;
        let mut index_cursor = None;
        let mut scanned = 0usize;
        let mut statistics = crate::QueryStatistics::default();
        let mut rows = Vec::new();
        let mut matching = 0u64;
        let mut retained_bytes = 0usize;
        let blocking = plan.blocking_sort();
        let scan_bound = plan.operators().iter().find_map(|o| {
            if let LogicalOperator::Limit(l) = o {
                l.scan_row_bound
            } else {
                None
            }
        });
        loop {
            crate::lexer::check_cancel(cancel, 0)?;
            if scan_bound.is_some_and(|bound| matching >= bound) {
                break;
            }
            let remaining = limits.maximum_scanned_records.saturating_sub(scanned);
            if remaining == 0 {
                return Err(failure(ErrorCode::Limit));
            }
            let count = limits
                .batch_records
                .min(remaining)
                .min(scan_bound.map_or(usize::MAX, |b| b.saturating_sub(matching) as usize));
            if count == 0 {
                break;
            }
            let batch_limits = DocumentScanLimits {
                maximum_records: count,
                maximum_bytes: limits.batch_bytes.min(memory.available()),
                maximum_scan_pages: 65536,
            };
            let (mut raw, examined, more) = match plan.scan()? {
                LogicalScan::Collection { .. } => {
                    let batch = match transaction.as_deref_mut() {
                        Some(tx) if self.read_request(plan.statement())?.include_invalid => tx
                            .scan_documents(
                                plan.collection(),
                                collection_cursor.as_ref(),
                                batch_limits,
                                orven_document::ValueLimits::default(),
                                cancel,
                            )?,
                        Some(tx) => tx.scan_effective_documents(
                            plan.collection(),
                            collection_cursor.as_ref(),
                            batch_limits,
                            orven_document::ValueLimits::default(),
                            cancel,
                        )?,
                        None => self.scan_collection_batch(
                            plan,
                            catalog,
                            collection_cursor.as_ref(),
                            batch_limits,
                            cancel,
                        )?,
                    };
                    collection_cursor = batch.next;
                    let rows = batch
                        .records
                        .into_iter()
                        .map(query_row)
                        .collect::<Result<Vec<_>, _>>()?;
                    (rows, batch.examined, collection_cursor.is_some())
                }
                LogicalScan::Index { .. } => {
                    let batch = self.scan_index_batch(
                        plan,
                        catalog,
                        index_cursor.as_ref(),
                        batch_limits,
                        cancel,
                    )?;
                    index_cursor = batch.next;
                    (batch.rows, batch.examined, index_cursor.is_some())
                }
            };
            for row in &mut raw {
                if row.lifecycle.is_some() {
                    continue;
                }
                row.lifecycle = match transaction.as_deref_mut() {
                    Some(tx) => {
                        tx.lifecycle_inspection(plan.collection(), row.identity.record(), cancel)?
                    }
                    None => orven_tx::DocumentSnapshot::new(
                        catalog.reader(),
                        catalog.selection().pin(),
                    )?
                    .lifecycle_inspection(
                        plan.collection(),
                        row.identity.record(),
                        catalog.lifecycle_time(),
                        cancel,
                    )?,
                };
            }
            memory.set(MemoryClass::Batch, rows_bytes(&raw)?)?;
            scanned = scanned.saturating_add(examined);
            if examined == 0 && more {
                return Err(failure(ErrorCode::Limit));
            }
            statistics.filter_input_rows = statistics.filter_input_rows.saturating_add(raw.len());
            let filtered = self.filter_batch(plan, catalog, raw, cancel)?;
            statistics.filter_output_rows =
                statistics.filter_output_rows.saturating_add(filtered.len());
            for row in filtered {
                if !specs.is_empty() {
                    if keys.is_empty() {
                        aggregate.observe(self, specs, &row, cancel)?;
                    } else {
                        groups.observe(self, keys, specs, &row, cancel)?;
                    }
                    memory.set(
                        MemoryClass::Aggregate,
                        aggregate
                            .memory_bytes()
                            .saturating_add(groups.memory_bytes()),
                    )?;
                    matching = matching.saturating_add(1);
                    continue;
                }
                let keep = blocking
                    || (matching >= offset && matching.saturating_sub(offset) < pagination.limit);
                matching = matching.saturating_add(1);
                if keep {
                    retained_bytes = retained_bytes
                        .saturating_add(
                            orven_document::measure_value(
                                &row.body,
                                orven_document::ValueLimits::default(),
                            )?
                            .estimated_memory_bytes,
                        )
                        .saturating_add(1024)
                        .saturating_add(crate::query_memory::lifecycle_bytes(&row)?);
                    if retained_bytes
                        > if blocking {
                            limits.maximum_sort_bytes
                        } else {
                            limits.maximum_result_bytes
                        }
                        || blocking && rows.len() >= limits.maximum_sort_rows
                    {
                        return Err(failure(ErrorCode::Limit));
                    }
                    memory.set(MemoryClass::Sort, retained_bytes)?;
                    rows.try_reserve(1)?;
                    rows.push(row);
                }
            }
            memory.set(MemoryClass::Batch, 0)?;
            if !more {
                break;
            }
        }
        if !specs.is_empty() {
            let aggregate_counts = if keys.is_empty() {
                aggregate.counts()
            } else {
                Vec::new()
            };
            let aggregate_sums = if keys.is_empty() {
                aggregate.sums(specs)
            } else {
                Vec::new()
            };
            let value = if keys.is_empty() {
                aggregate.finish(specs)?
            } else {
                groups.finish(specs, pagination.limit, cancel)?
            };
            if orven_document::measure_value(&value, orven_document::ValueLimits::default())?
                .estimated_memory_bytes
                > limits.maximum_result_bytes
            {
                return Err(failure(ErrorCode::Limit));
            }
            memory.set(
                MemoryClass::Result,
                orven_document::measure_value(&value, orven_document::ValueLimits::default())?
                    .estimated_memory_bytes,
            )?;
            return Ok(QueryOutput {
                statistics,
                encoded_result_bytes: 0,
                memory: memory.usage(),
                aggregate_sums,
                aggregate_counts,
                matched_records: matching,
                aggregate: Some(value),
                rows: Vec::new(),
                next: None,
                scanned_records: scanned,
            });
        }
        if blocking {
            statistics.sort_input_rows = rows.len();
            memory.set(MemoryClass::Sort, 0)?;
            let (sorted, charged) = self.sort_rows_counted(
                plan,
                catalog,
                rows,
                limits.maximum_sort_bytes.min(memory.available()),
                cancel,
            )?;
            memory.set(MemoryClass::Sort, charged)?;
            rows = sorted;
            rows = rows
                .into_iter()
                .skip(offset as usize)
                .take(pagination.limit as usize)
                .collect();
        }
        let mut projected = Vec::new();
        let mut iter = rows.into_iter();
        let mut bytes = 0usize;
        loop {
            let batch: Vec<_> = iter.by_ref().take(limits.batch_records).collect();
            if batch.is_empty() {
                break;
            }
            memory.set(MemoryClass::Batch, rows_bytes(&batch)?)?;
            let output = self.project_batch(plan, catalog, batch, cancel)?;
            for row in output {
                bytes = bytes
                    .saturating_add(
                        orven_document::measure_value(
                            &row.body,
                            orven_document::ValueLimits::default(),
                        )?
                        .estimated_memory_bytes,
                    )
                    .saturating_add(1024);
                if bytes > limits.maximum_result_bytes {
                    return Err(failure(ErrorCode::Limit));
                }
                memory.set(MemoryClass::Result, bytes)?;
                projected.try_reserve(1)?;
                projected.push(row);
            }
        }
        let next = if let Some(context) = context {
            let consumed = rank.saturating_add(projected.len() as u64);
            if matching > offset.saturating_add(projected.len() as u64) {
                Some(crate::QueryCursor::new_pinned(context, consumed))
            } else {
                None
            }
        } else {
            None
        };
        Ok(QueryOutput {
            statistics,
            encoded_result_bytes: 0,
            memory: memory.usage(),
            aggregate_sums: Vec::new(),
            aggregate_counts: Vec::new(),
            matched_records: matching,
            aggregate: None,
            next,
            rows: projected,
            scanned_records: scanned,
        })
    }
}
