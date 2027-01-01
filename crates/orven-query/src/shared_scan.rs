use crate::{
    AggregateKind, BoundScript, ExecutionError, PinnedCatalog, QueryBaseline, QueryOutput,
    QuerySemantics,
};
use orven_catalog::CatalogRoots;
use orven_core::{cancellation::CancellationToken, page::PageReader, value::DocumentValue as V};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SharedScanEligibility {
    pub eligible: bool,
    pub reason: &'static str,
}
impl QueryBaseline {
    pub fn shared_scan_eligibility<R: PageReader + ?Sized>(
        &self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        semantics: QuerySemantics,
        cancel: &CancellationToken,
    ) -> Result<SharedScanEligibility, ExecutionError> {
        semantics.validate()?;
        catalog.check(bound, catalog.statement())?;
        let reason = if !self.registry.same_authority(&catalog.registry)
            || self.pin.root().store_id() != catalog.root().store_id()
            || self.pin.root().database() != catalog.root().database()
        {
            Some("scope_changed")
        } else if self.semantics != semantics
            || self.query != bound.normalized_query(catalog.statement(), cancel)?
            || self.parameters
                != <[u8; 32]>::from(Sha256::digest(bound.parameters().canonical_data(cancel)?))
        {
            Some("semantic_context_changed")
        } else if self.state_context != catalog.state_cache_key(cancel)? {
            Some("state_scope_policy_or_visibility_changed")
        } else if self.lifecycle_context != catalog.lifecycle_cache_key(cancel)?
            || bound.time_dependent_query(catalog.statement(), cancel)?
        {
            Some("lifecycle_time_or_policy_changed")
        } else if !self
            .dependency_context
            .same_visibility(&catalog.dependency_cache_key(cancel)?)
        {
            Some("dependency_scope_policy_or_visibility_changed")
        } else if !self.schema_compatibility(catalog, cancel)?.compatible {
            Some("schema_changed")
        } else {
            let key = catalog
                .collection()
                .ok_or(orven_catalog::CatalogError::Missing)?
                .data_root_key()?;
            let current = CatalogRoots::lookup(catalog.reader(), catalog.root(), &key, cancel)?;
            if current != self.data_root {
                Some("immutable_collection_pages_differ")
            } else {
                None
            }
        };
        Ok(SharedScanEligibility {
            eligible: reason.is_none(),
            reason: reason.unwrap_or("identical_immutable_collection_and_semantics"),
        })
    }
    pub(crate) fn cached_output(&self) -> Result<QueryOutput, ExecutionError> {
        let mut values = BTreeMap::new();
        let mut aggregate_sums = Vec::new();
        let mut aggregate_counts = Vec::new();
        for seed in &self.seeds {
            let sum = if seed.kind == AggregateKind::Count || matches!(seed.value, V::Null) {
                None
            } else {
                Some(seed.value.clone())
            };
            let value = if seed.kind == AggregateKind::Average {
                crate::aggregate_execution::average(sum.clone(), seed.count)?
            } else {
                seed.value.clone()
            };
            values.insert(seed.alias.clone(), value);
            aggregate_counts.push(seed.count);
            aggregate_sums.push(sum);
        }
        Ok(QueryOutput {
            statistics: crate::QueryStatistics::default(),
            encoded_result_bytes: 0,
            memory: crate::QueryMemoryUsage::default(),
            aggregate: Some(V::Object(values)),
            rows: Vec::new(),
            next: None,
            scanned_records: 0,
            matched_records: self.matched,
            aggregate_counts,
            aggregate_sums,
        })
    }
}
