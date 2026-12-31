use crate::{
    BoundScript, ErrorCode, ExecutionError, LogicalOperator, LogicalScan, PinnedCatalog,
    PlanCacheKey, QueryExecutionLimits, QueryOutput, QueryPlan, QuerySemantics,
    execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
#[derive(Clone, Copy)]
pub struct PlanCacheLimits {
    pub maximum_entries: usize,
    pub maximum_bytes: usize,
}
impl Default for PlanCacheLimits {
    fn default() -> Self {
        Self {
            maximum_entries: 128,
            maximum_bytes: 16_777_216,
        }
    }
}
#[derive(Clone, Copy, Default, Debug, serde::Serialize)]
pub struct PlanCacheUsage {
    pub entries: usize,
    pub charged_bytes: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub invalidations: u64,
}
struct Entry {
    key: PlanCacheKey,
    scan: LogicalScan,
    bytes: usize,
}
pub struct PlanCache {
    entries: Vec<Entry>,
    limits: PlanCacheLimits,
    usage: PlanCacheUsage,
    fixed: usize,
}
impl PlanCache {
    pub fn new(mut limits: PlanCacheLimits) -> Result<Self, ExecutionError> {
        if limits.maximum_entries == 0
            || limits.maximum_entries > 1024
            || limits.maximum_bytes < 4096
            || limits.maximum_bytes > 67_108_864
        {
            return Err(failure(ErrorCode::InvalidLimits));
        }
        limits.maximum_entries = limits
            .maximum_entries
            .min((limits.maximum_bytes / 8192).max(1));
        let mut entries = Vec::new();
        entries.try_reserve_exact(limits.maximum_entries)?;
        let fixed = size_of::<Self>() + entries.capacity() * size_of::<Entry>();
        if fixed > limits.maximum_bytes {
            return Err(failure(ErrorCode::Limit));
        }
        Ok(Self {
            entries,
            limits,
            fixed,
            usage: PlanCacheUsage {
                charged_bytes: fixed,
                ..PlanCacheUsage::default()
            },
        })
    }
    pub fn usage(&self) -> PlanCacheUsage {
        self.usage
    }
    pub fn clear(&mut self) {
        self.usage.invalidations = self
            .usage
            .invalidations
            .saturating_add(self.entries.len() as u64);
        self.entries.clear();
        self.usage.entries = 0;
        self.usage.charged_bytes = self.fixed;
    }
    fn remove(&mut self, index: usize) {
        let entry = self.entries.remove(index);
        self.usage.charged_bytes = self.usage.charged_bytes.saturating_sub(entry.bytes);
        self.usage.entries = self.entries.len();
    }
    fn lookup(&mut self, key: &PlanCacheKey) -> Option<LogicalScan> {
        for index in (0..self.entries.len()).rev() {
            let stored = &self.entries.get(index)?.key;
            if stored.registry.same_authority(&key.registry)
                && stored.branch == key.branch
                && stored.collection == key.collection
                && !stored.root.same_version(&key.root)
            {
                self.remove(index);
                self.usage.invalidations = self.usage.invalidations.saturating_add(1);
            }
        }
        let Some(index) = self.entries.iter().position(|e| e.key.same_as(key)) else {
            self.usage.misses = self.usage.misses.saturating_add(1);
            return None;
        };
        let entry = self.entries.remove(index);
        let scan = entry.scan.clone();
        self.entries.push(entry);
        self.usage.hits = self.usage.hits.saturating_add(1);
        Some(scan)
    }
    fn admit(&mut self, key: PlanCacheKey, scan: &LogicalScan) -> Result<bool, ExecutionError> {
        let bytes = key.memory_bytes()
            + match scan {
                LogicalScan::Collection { .. } => 1024,
                LogicalScan::Index { definition, bounds } => {
                    definition.memory_bytes() + bounds.memory_bytes() + 1024
                }
            };
        if bytes.saturating_add(self.fixed) > self.limits.maximum_bytes {
            return Ok(false);
        }
        while self.entries.len() >= self.limits.maximum_entries
            || self.usage.charged_bytes.saturating_add(bytes) > self.limits.maximum_bytes
        {
            if self.entries.is_empty() {
                return Ok(false);
            }
            self.remove(0);
            self.usage.evictions = self.usage.evictions.saturating_add(1);
        }
        self.entries.push(Entry {
            key,
            scan: scan.clone(),
            bytes,
        });
        self.usage.entries = self.entries.len();
        self.usage.charged_bytes = self.usage.charged_bytes.saturating_add(bytes);
        Ok(true)
    }
}
pub struct CachedQueryOutput {
    pub output: QueryOutput,
    pub cache_hit: bool,
    pub cache: PlanCacheUsage,
}
impl BoundScript<'_, '_> {
    pub fn prepare_cached<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cache: &mut PlanCache,
        semantics: QuerySemantics,
        cancel: &CancellationToken,
    ) -> Result<(QueryPlan, bool), ExecutionError> {
        let key = self.plan_cache_key(catalog, semantics, cancel)?;
        if let Some(scan) = cache.lookup(&key) {
            let mut plan = self.logical_plan(catalog, cancel)?;
            let indexed = matches!(scan, LogicalScan::Index { .. });
            *plan
                .operators
                .first_mut()
                .ok_or_else(|| failure(ErrorCode::InvalidArgument))? = LogicalOperator::Scan(scan);
            if indexed {
                for operator in &mut plan.operators {
                    if let LogicalOperator::Limit(limit) = operator {
                        limit.scan_row_bound = None;
                    }
                }
            }
            plan.selection_reason = "validated_cached_access_path";
            self.validate_plan(&plan, catalog, cancel)?;
            return Ok((plan, true));
        }
        let plan = self.plan_query(catalog, cancel)?;
        cache.admit(key, plan.scan()?)?;
        Ok((plan, false))
    }
    pub fn execute_cached<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cache: &mut PlanCache,
        semantics: QuerySemantics,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<CachedQueryOutput, ExecutionError> {
        let start = std::time::Instant::now();
        let token = crate::query_deadline::window(limits, cancel)?;
        let reader = catalog.reader().fork_reader();
        let pinned = catalog.with_reader(&reader);
        let (plan, cache_hit) = self.prepare_cached(&pinned, cache, semantics, &token)?;
        let charged = cache.usage().charged_bytes;
        let remaining = limits
            .maximum_memory_bytes
            .checked_sub(charged)
            .filter(|n| *n >= 1024)
            .ok_or_else(|| failure(ErrorCode::Limit))?;
        let mut output = self.execute_prepared_plan(
            &plan,
            &pinned,
            QueryExecutionLimits {
                maximum_memory_bytes: remaining,
                ..limits
            },
            &token,
        )?;
        output.memory.cache_peak_bytes = charged;
        output.memory.peak_charged_bytes = output.memory.peak_charged_bytes.saturating_add(charged);
        let pages = output
            .statistics
            .logical_page_read_requests
            .unwrap_or(0)
            .saturating_add(reader.page_read_requests());
        let bytes = output
            .statistics
            .logical_page_bytes_returned
            .unwrap_or(0)
            .saturating_add(reader.page_bytes_returned());
        output.finish_statistics(start, Some((pages, bytes)));
        crate::query_deadline::finish(
            Ok(CachedQueryOutput {
                output,
                cache_hit,
                cache: cache.usage(),
            }),
            &token,
        )
    }
}
