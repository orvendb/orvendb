use crate::{
    DependencyInspectionLimits, DocumentSnapshot, TransactionError,
    dependency_storage::{
        dependency_root, dependency_scope, index_key, policy_key, snapshot_dependency_keys,
    },
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyError, DependencyGraphShape, DependencyPredicate, DependencyTopology,
};
use std::collections::BTreeMap;
pub struct DependencyPredicateIntegrityReport {
    pub active: usize,
    pub policy_versions: usize,
    pub target_entries: usize,
    pub collection_entries: usize,
    pub unsatisfied: usize,
    pub missing_targets: usize,
    pub combined_shape: DependencyGraphShape,
    pub maximum_affected: usize,
}
impl DependencyPredicateIntegrityReport {
    pub fn is_healthy(&self) -> bool {
        self.unsatisfied == 0 && self.missing_targets == 0
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn inspect_dependency_predicates(
        &self,
        limits: DependencyInspectionLimits,
        cancel: &CancellationToken,
    ) -> Result<DependencyPredicateIntegrityReport, TransactionError> {
        if limits.maximum_edges == 0
            || limits.maximum_edges > 8192
            || limits.maximum_index_entries == 0
            || limits.maximum_index_entries > 16384
            || limits.maximum_policy_versions == 0
            || limits.maximum_policy_versions > 65536
            || limits.maximum_bytes < 1024
            || limits.maximum_bytes > 67_108_864
        {
            return Err(DependencyError::Limit.into());
        }
        let predicates = self.dependency_predicates(cancel)?;
        if predicates.len() > limits.maximum_edges {
            return Err(DependencyError::Limit.into());
        }
        let active: BTreeMap<_, _> = predicates
            .iter()
            .map(|p| (p.definition.id.clone(), p))
            .collect();
        let scope = dependency_scope(self.branch())?;
        let mut charged = 0usize;
        let mut counts = Vec::new();
        for root in [
            "predicate_targets",
            "predicate_collections",
            "predicate_policies",
        ] {
            let maximum = if root == "predicate_policies" {
                limits.maximum_policy_versions
            } else {
                limits.maximum_index_entries
            };
            let tree = dependency_root(root)?;
            let page = snapshot_dependency_keys(
                self.reader,
                self.root(),
                &tree,
                b"",
                None,
                maximum,
                cancel,
            )?;
            if page.more {
                return Err(DependencyError::Limit.into());
            }
            counts.push(page.keys.len());
            let mut versions: BTreeMap<_, u64> = BTreeMap::new();
            for key in page.keys {
                cancel.check()?;
                let bytes = crate::document_snapshot::snapshot_bytes(
                    self.reader,
                    self.root(),
                    &tree,
                    &key,
                    65536,
                    cancel,
                )?
                .ok_or(DependencyError::Encoding)?;
                charged = charged
                    .saturating_add(bytes.len().saturating_mul(3))
                    .saturating_add(1024);
                if charged > limits.maximum_bytes {
                    return Err(DependencyError::Limit.into());
                }
                let predicate = DependencyPredicate::decode_in_scope(&bytes, scope.clone())?;
                let id = &predicate.definition.id;
                let expected = match root {
                    "predicate_targets" => index_key(&predicate.definition.target, id),
                    "predicate_collections" => {
                        crate::predicate_storage::collection_key(&predicate)?
                    }
                    _ => policy_key(id, predicate.policy.version()),
                };
                if expected != key {
                    return Err(DependencyError::Encoding.into());
                }
                if root == "predicate_policies" {
                    let previous = versions.entry(id.clone()).or_insert(0);
                    if predicate.policy.version()
                        != previous.checked_add(1).ok_or(DependencyError::Policy)?
                    {
                        return Err(DependencyError::Policy.into());
                    }
                    *previous = predicate.policy.version();
                } else if active.get(id).copied() != Some(&predicate) {
                    return Err(DependencyError::Encoding.into());
                }
            }
            if root == "predicate_policies" {
                for predicate in &predicates {
                    if versions.get(&predicate.definition.id) != Some(&predicate.policy.version()) {
                        return Err(DependencyError::Policy.into());
                    }
                }
            } else if counts.last() != Some(&predicates.len()) {
                return Err(DependencyError::Encoding.into());
            }
        }
        let observations = self.predicate_observations(cancel)?;
        let edges = self.dependency_graph_edges(cancel)?;
        let plan = crate::predicate_plan::make_predicate_plan(
            &edges,
            &observations,
            self.dependency_graph_limits(cancel)?,
            cancel,
        )?;
        let topology =
            DependencyTopology::with_evidence(&edges, &plan.records, &plan.links, cancel)?;
        let mut missing_targets = 0;
        for predicate in &predicates {
            if self
                .dependency_document(&predicate.definition.target, cancel)?
                .is_none()
            {
                missing_targets += 1;
            }
        }
        Ok(DependencyPredicateIntegrityReport {
            active: predicates.len(),
            target_entries: counts.first().copied().ok_or(DependencyError::Encoding)?,
            collection_entries: counts.get(1).copied().ok_or(DependencyError::Encoding)?,
            policy_versions: counts.get(2).copied().ok_or(DependencyError::Encoding)?,
            unsatisfied: observations.iter().filter(|o| !o.is_satisfied()).count(),
            missing_targets,
            combined_shape: topology.analyze(cancel)?,
            maximum_affected: topology.validate_reservations(
                self.dependency_graph_limits(cancel)?.maximum_affected,
                cancel,
            )?,
        })
    }
}
