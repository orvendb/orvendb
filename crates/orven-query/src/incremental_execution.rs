use crate::{
    AggregateKind, BoundScript, ErrorCode, ExecutionError, PinnedCatalog, QueryExecutionLimits,
    QueryOutput, QuerySemantics, execution_error::failure,
};
use orven_branch::{RootPin, RootRegistry};
use orven_core::{
    CollectionId, Revision,
    cancellation::CancellationToken,
    page::PageReader,
    value::{Decimal, DocumentValue as V},
};
use orven_speculation::{AggregateSpec, ExactDeltaAccumulator, Filter, ScanRow, SumValue};
use orven_tx::{CommittedChanges, DocumentSnapshot};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};
#[derive(Clone)]
pub(crate) struct DeltaSeed {
    pub(crate) alias: String,
    pub(crate) kind: AggregateKind,
    pub(crate) field: Option<String>,
    pub(crate) value: V,
    pub(crate) count: u64,
    pub(crate) numeric_type: Option<crate::ValueType>,
}
pub struct QueryBaseline {
    pub(crate) state_context: crate::StateCacheKey,
    pub(crate) dependency_context: crate::DependencyCacheKey,
    pub(crate) lifecycle_time: orven_tx::LifecycleReadTime,
    pub(crate) lifecycle_context: crate::LifecycleCacheKey,
    pub(crate) data_root: Option<orven_storage::tree::TreeRoot>,
    pub(crate) registry: RootRegistry,
    pub(crate) pin: Arc<RootPin>,
    pub(crate) collection: CollectionId,
    pub(crate) schema: Option<Revision>,
    pub(crate) schema_fingerprint: Option<[u8; 32]>,
    pub(crate) query: [u8; 32],
    pub(crate) parameters: [u8; 32],
    pub(crate) semantics: QuerySemantics,
    pub(crate) seeds: Vec<DeltaSeed>,
    pub(crate) scanned: usize,
    pub(crate) matched: u64,
}
impl QueryBaseline {
    pub fn observed_scan_records(&self) -> usize {
        self.scanned
    }
    pub fn memory_bytes(&self) -> usize {
        8192 + self
            .seeds
            .iter()
            .map(|s| s.alias.capacity() + s.field.as_ref().map_or(0, String::capacity) + 512)
            .sum::<usize>()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueryStrategy {
    Direct(&'static str),
    Incremental,
    SharedPages,
}
pub struct IncrementalOutput {
    pub output: QueryOutput,
    pub strategy: QueryStrategy,
    pub changed_records: usize,
}
fn reference(error: orven_speculation::ReferenceError) -> ExecutionError {
    orven_core::Error::with_source(error.kind(), error).into()
}
fn decimal(value: &V) -> Result<Option<Decimal>, ExecutionError> {
    Ok(match value {
        V::Null => None,
        V::Integer(n) => Some(Decimal::new(i128::from(*n), 0)?),
        V::Unsigned(n) => Some(Decimal::new(i128::from(*n), 0)?),
        _ => return Err(failure(ErrorCode::TypeMismatch)),
    })
}
impl BoundScript<'_, '_> {
    pub fn capture_baseline<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        semantics: QuerySemantics,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<QueryBaseline, ExecutionError> {
        semantics.validate()?;
        if !self.incremental_eligibility(catalog, cancel)?.eligible {
            return Err(failure(ErrorCode::ExecutionUnsupported));
        }
        let output = self.execute_query(catalog, limits, cancel)?;
        let V::Object(values) = output
            .aggregate
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?
        else {
            return Err(failure(ErrorCode::InvalidArgument));
        };
        let mut seeds = Vec::new();
        for (index, spec) in self
            .read_request(catalog.statement())?
            .aggregates
            .iter()
            .enumerate()
        {
            seeds.push(DeltaSeed {
                alias: spec.alias.clone(),
                kind: spec.kind,
                field: spec
                    .field
                    .map(|id| self.exact_sum_field(id, catalog))
                    .transpose()?
                    .flatten(),
                value: if spec.kind == AggregateKind::Count {
                    values
                        .get(&spec.alias)
                        .ok_or_else(|| failure(ErrorCode::InvalidArgument))?
                        .clone()
                } else {
                    output
                        .aggregate_sums
                        .get(index)
                        .and_then(|v| v.clone())
                        .unwrap_or(V::Null)
                },
                count: output.aggregate_counts.get(index).copied().unwrap_or(0),
                numeric_type: spec
                    .field
                    .map(|id| {
                        let path = self.script.arena().field_path(id)?;
                        Ok::<_, ExecutionError>(
                            catalog.path_type(path, path.segments().len())?.kind,
                        )
                    })
                    .transpose()?
                    .flatten(),
            });
        }
        Ok(QueryBaseline {
            state_context: catalog.state_cache_key(cancel)?,
            dependency_context: catalog.dependency_cache_key(cancel)?,
            lifecycle_time: catalog.lifecycle_time().clone(),
            lifecycle_context: catalog.lifecycle_cache_key(cancel)?,
            data_root: orven_catalog::CatalogRoots::lookup(
                catalog.reader(),
                catalog.root(),
                &catalog
                    .collection()
                    .ok_or(orven_catalog::CatalogError::Missing)?
                    .data_root_key()?,
                cancel,
            )?,
            registry: catalog.registry.clone(),
            pin: catalog.selection().shared_pin(),
            collection: catalog
                .collection()
                .ok_or(orven_catalog::CatalogError::Missing)?
                .id()
                .clone(),
            schema: catalog.schema().map(|s| s.identity().revision()),
            schema_fingerprint: crate::schema_compatibility::schema_fingerprint(catalog)?,
            query: self.normalized_query(catalog.statement(), cancel)?,
            parameters: Sha256::digest(self.parameters().canonical_data(cancel)?).into(),
            semantics,
            seeds,
            scanned: output.scanned_records,
            matched: output.matched_records,
        })
    }
    pub fn execute_incremental<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        baseline: &QueryBaseline,
        changes: &[&CommittedChanges],
        semantics: QuerySemantics,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<IncrementalOutput, ExecutionError> {
        let start = std::time::Instant::now();
        let token = crate::query_deadline::window(limits, cancel)?;
        let counted = catalog.reader().fork_reader();
        let pinned = catalog.with_reader(&counted);
        let mut output = crate::query_deadline::finish(
            self.execute_incremental_bounded(&pinned, baseline, changes, semantics, limits, &token),
            &token,
        )?;
        if !matches!(output.strategy, QueryStrategy::Direct(_)) {
            let mut memory = crate::query_memory::QueryMemory::new(limits.maximum_memory_bytes);
            memory.set(
                crate::query_memory::MemoryClass::Cache,
                baseline.memory_bytes(),
            )?;
            memory.set(
                crate::query_memory::MemoryClass::Batch,
                output.output.memory.batch_peak_bytes,
            )?;
            memory.set(
                crate::query_memory::MemoryClass::Aggregate,
                output.output.memory.aggregate_peak_bytes,
            )?;
            if let Some(value) = &output.output.aggregate {
                memory.set(
                    crate::query_memory::MemoryClass::Result,
                    orven_document::measure_value(value, orven_document::ValueLimits::default())?
                        .estimated_memory_bytes,
                )?;
            }
            output.output.memory = memory.usage();
        }
        output
            .output
            .bound_result(limits.maximum_response_bytes, &token)?;
        let previous = output
            .output
            .statistics
            .logical_page_read_requests
            .unwrap_or(0);
        let previous_bytes = output
            .output
            .statistics
            .logical_page_bytes_returned
            .unwrap_or(0);
        output.output.finish_statistics(
            start,
            Some((
                previous.saturating_add(counted.page_read_requests()),
                previous_bytes.saturating_add(counted.page_bytes_returned()),
            )),
        );
        crate::query_deadline::finish(Ok(output), &token)
    }
    fn execute_incremental_bounded<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        baseline: &QueryBaseline,
        changes: &[&CommittedChanges],
        semantics: QuerySemantics,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<IncrementalOutput, ExecutionError> {
        limits.validate()?;
        semantics.validate()?;
        let direct = |reason| {
            self.execute_query(catalog, limits, cancel)
                .map(|output| IncrementalOutput {
                    output,
                    strategy: QueryStrategy::Direct(reason),
                    changed_records: 0,
                })
        };
        if !baseline
            .state_context
            .same_policy(&catalog.state_cache_key(cancel)?)
            || self.state_dependent_query(catalog.statement(), cancel)?
        {
            return direct("state_policy_or_metadata_requires_direct_evaluation");
        }
        if catalog
            .lifecycle_cache_key(cancel)?
            .requires_time_evaluation()
            || baseline.lifecycle_context.requires_time_evaluation()
            || self.time_dependent_query(catalog.statement(), cancel)?
        {
            return direct("time_dependent_lifecycle_requires_direct_evaluation");
        }
        if !baseline
            .dependency_context
            .same_graph(&catalog.dependency_cache_key(cancel)?)
        {
            return direct("dependency_graph_or_policy_changed");
        }
        if !baseline.schema_compatibility(catalog, cancel)?.compatible {
            return direct("incompatible_schema");
        }
        if !self.incremental_eligibility(catalog, cancel)?.eligible {
            return direct("ineligible_query");
        }
        if !baseline.registry.same_authority(&catalog.registry)
            || baseline.collection
                != *catalog
                    .collection()
                    .ok_or(orven_catalog::CatalogError::Missing)?
                    .id()
            || baseline.schema != catalog.schema().map(|s| s.identity().revision())
            || baseline.semantics != semantics
            || baseline.query != self.normalized_query(catalog.statement(), cancel)?
            || baseline.parameters
                != <[u8; 32]>::from(Sha256::digest(self.parameters().canonical_data(cancel)?))
        {
            return direct("incompatible_semantics");
        }
        if baseline.pin.root().store_id() != catalog.root().store_id()
            || baseline.pin.root().database() != catalog.root().database()
        {
            return direct("incompatible_scope");
        }
        let dependency_delta = if baseline.dependency_context.managed()
            || catalog.dependency_cache_key(cancel)?.managed()
        {
            let composed = baseline.compose_changes(
                catalog,
                changes,
                crate::DeltaCompositionLimits {
                    maximum_entries: limits.maximum_scanned_records,
                    ..Default::default()
                },
                cancel,
            )?;
            if let crate::DeltaComposition::Direct(reason) = composed {
                return direct(reason);
            }
            Some(composed)
        } else {
            None
        };
        if baseline
            .shared_scan_eligibility(self, catalog, semantics, cancel)?
            .eligible
        {
            return Ok(IncrementalOutput {
                output: baseline.cached_output()?,
                strategy: QueryStrategy::SharedPages,
                changed_records: 0,
            });
        }
        let composed = match dependency_delta {
            Some(delta) => delta,
            None => baseline.compose_changes(
                catalog,
                changes,
                crate::DeltaCompositionLimits {
                    maximum_entries: limits.maximum_scanned_records,
                    ..Default::default()
                },
                cancel,
            )?,
        };
        let mut delta_memory = crate::query_memory::QueryMemory::new(limits.maximum_memory_bytes);
        delta_memory.set(
            crate::query_memory::MemoryClass::Cache,
            baseline.memory_bytes(),
        )?;
        let keys = match composed {
            crate::DeltaComposition::Ready(delta) => {
                delta_memory.set(
                    crate::query_memory::MemoryClass::Aggregate,
                    delta
                        .memory_bytes
                        .saturating_add(baseline.seeds.len().saturating_mul(1024)),
                )?;
                if !baseline.delta_strategy(&delta)?.prefers_delta {
                    return direct("divergent_change_cost");
                }
                delta.keys
            }
            crate::DeltaComposition::Direct(reason) => return direct(reason),
        };
        let plan = self.logical_plan(catalog, cancel)?;
        let before = DocumentSnapshot::new(catalog.reader(), &baseline.pin)?;
        let after = DocumentSnapshot::new(catalog.reader(), catalog.selection().pin())?;
        let mut states = Vec::new();
        for seed in &baseline.seeds {
            let count = baseline.matched;
            let sum = decimal(&seed.value)?;
            states.push(
                ExactDeltaAccumulator::new(
                    count,
                    SumValue {
                        sum: if seed.kind == AggregateKind::Count {
                            None
                        } else {
                            sum
                        },
                        contributing_rows: if seed.kind == AggregateKind::Count || sum.is_none() {
                            0
                        } else {
                            seed.count
                        },
                    },
                )
                .map_err(reference)?,
            );
        }
        let mut count = 0usize;
        let mut pair_peak = 0usize;
        for id in &keys {
            crate::lexer::check_cancel(cancel, 0)?;
            let mut sides = Vec::new();
            for (snapshot, time) in [
                (&before, &baseline.lifecycle_time),
                (&after, catalog.lifecycle_time()),
            ] {
                let row = snapshot
                    .effective_document(&baseline.collection, id, time, cancel)?
                    .map(crate::index_operator::query_row)
                    .transpose()?;
                let rows = self.filter_batch(&plan, catalog, row.into_iter().collect(), cancel)?;
                sides.push(rows.into_iter().next());
            }
            let pair_bytes = sides.iter().flatten().try_fold(0usize, |sum, row| {
                Ok::<_, ExecutionError>(
                    sum.saturating_add(crate::query_memory::rows_bytes(std::slice::from_ref(row))?),
                )
            })?;
            pair_peak = pair_peak.max(pair_bytes);
            delta_memory.set(crate::query_memory::MemoryClass::Batch, pair_peak)?;
            for (seed, state) in baseline.seeds.iter().zip(&mut states) {
                let spec =
                    seed.field
                        .as_ref()
                        .map_or(AggregateSpec::Count, |field| AggregateSpec::Sum {
                            field: field.clone(),
                        });
                for (index, row) in sides.iter().enumerate() {
                    if let Some(row) = row {
                        let fields = seed
                            .field
                            .as_ref()
                            .and_then(|f| match &row.body {
                                V::Object(fields) => fields.get(f).map(|v| (f.clone(), v.clone())),
                                _ => None,
                            })
                            .into_iter()
                            .collect::<BTreeMap<_, _>>();
                        let scan =
                            ScanRow::new(id.as_str().as_bytes(), fields).map_err(reference)?;
                        let change = if index == 0 {
                            orven_speculation::delete_contribution(&scan, &Filter::all(), &spec)
                        } else {
                            orven_speculation::insert_contribution(&scan, &Filter::all(), &spec)
                        }
                        .map_err(reference)?;
                        state.apply(change).map_err(reference)?;
                    }
                }
            }
            count += 1;
        }
        let mut values = BTreeMap::new();
        let mut aggregate_counts = Vec::new();
        let mut aggregate_sums = Vec::new();
        let mut matched_records = 0;
        for (seed, state) in baseline.seeds.iter().zip(states) {
            matched_records = state.matched();
            if matched_records > 1_000_000 {
                return Err(failure(ErrorCode::Limit));
            }
            aggregate_counts.push(if seed.kind == AggregateKind::Count {
                state.matched()
            } else {
                state.sum().map_err(reference)?.contributing_rows
            });
            let value = if seed.kind == AggregateKind::Count {
                V::Unsigned(state.matched())
            } else {
                let sum = state.sum().map_err(reference)?;
                match sum.sum {
                    None => V::Null,
                    Some(value) => match seed.numeric_type {
                        Some(crate::ValueType::Unsigned) => V::Unsigned(
                            u64::try_from(value.coefficient())
                                .map_err(|_| failure(ErrorCode::NumericOverflow))?,
                        ),
                        _ => V::Integer(
                            i64::try_from(value.coefficient())
                                .map_err(|_| failure(ErrorCode::NumericOverflow))?,
                        ),
                    },
                }
            };
            aggregate_sums.push(
                if seed.kind == AggregateKind::Count || matches!(value, V::Null) {
                    None
                } else {
                    Some(value.clone())
                },
            );
            let value = if seed.kind == AggregateKind::Average {
                crate::aggregate_execution::average(
                    (!matches!(value, V::Null)).then_some(value),
                    state.sum().map_err(reference)?.contributing_rows,
                )?
            } else {
                value
            };
            values.insert(seed.alias.clone(), value);
        }
        Ok(IncrementalOutput {
            output: QueryOutput {
                statistics: crate::QueryStatistics::default(),
                encoded_result_bytes: 0,
                memory: delta_memory.usage(),
                aggregate_sums,
                aggregate_counts,
                matched_records,
                aggregate: Some(V::Object(values)),
                rows: Vec::new(),
                next: None,
                scanned_records: count.saturating_mul(2),
            },
            strategy: QueryStrategy::Incremental,
            changed_records: count,
        })
    }
}
