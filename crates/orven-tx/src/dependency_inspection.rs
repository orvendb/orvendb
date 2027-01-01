use crate::{
    DependencyDirection, DocumentSnapshot, LifecycleReadTime, TransactionError,
    dependency_storage::{
        decode_edge, dependency_root, dependency_scope, index_key, policy_key,
        snapshot_dependency_keys,
    },
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyEdge, DependencyError, DependencyGraphShape, DependencyRecord, DependencyTopology,
};
use std::collections::BTreeMap;
#[derive(Clone, Copy)]
pub struct DependencyInspectionLimits {
    pub maximum_edges: usize,
    pub maximum_index_entries: usize,
    pub maximum_policy_versions: usize,
    pub maximum_bytes: usize,
}
impl Default for DependencyInspectionLimits {
    fn default() -> Self {
        Self {
            maximum_edges: 4096,
            maximum_index_entries: 8192,
            maximum_policy_versions: 8192,
            maximum_bytes: 16_777_216,
        }
    }
}
pub struct DependencyIntegrityReport {
    pub predicates: crate::DependencyPredicateIntegrityReport,
    pub shape: DependencyGraphShape,
    pub forward_entries: usize,
    pub reverse_entries: usize,
    pub policy_versions: usize,
    pub missing_source_edges: usize,
    pub missing_target_edges: usize,
    pub unsatisfied_edges: usize,
    pub maximum_affected: usize,
}
impl DependencyIntegrityReport {
    pub fn is_healthy(&self) -> bool {
        self.predicates.is_healthy()
            && self.missing_source_edges == 0
            && self.missing_target_edges == 0
            && self.unsatisfied_edges == 0
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub(crate) fn dependency_document(
        &self,
        record: &DependencyRecord,
        cancel: &CancellationToken,
    ) -> Result<Option<orven_document::StoredDocument>, TransactionError> {
        if record.scope() != &dependency_scope(self.branch())? {
            return Err(DependencyError::Scope.into());
        }
        let reference = record.reference()?;
        let collection = orven_catalog::CatalogView::new(self.reader, self.root()).collection(
            orven_catalog::CollectionSelector::Id(reference.collection()),
            cancel,
        )?;
        if collection.is_none_or(|c| c.is_retired()) {
            return Ok(None);
        }
        self.document(
            reference.collection(),
            reference.record(),
            orven_document::ValueLimits::default(),
            cancel,
        )
    }
    fn inspect_dependency_index(
        &self,
        direction: DependencyDirection,
        active: &BTreeMap<&str, &DependencyEdge>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<usize, TransactionError> {
        let tree = dependency_root(direction.root())?;
        let page =
            snapshot_dependency_keys(self.reader, self.root(), &tree, b"", None, maximum, cancel)?;
        if page.more {
            return Err(DependencyError::Limit.into());
        }
        let count = page.keys.len();
        for key in page.keys {
            cancel.check()?;
            let name = key
                .rsplit(|b| *b == 0)
                .next()
                .ok_or(DependencyError::Encoding)?;
            let name = std::str::from_utf8(name).map_err(|_| DependencyError::Encoding)?;
            let edge = active.get(name).ok_or(DependencyError::Encoding)?;
            let bytes = crate::document_snapshot::snapshot_bytes(
                self.reader,
                self.root(),
                &tree,
                &key,
                65536,
                cancel,
            )?
            .ok_or(DependencyError::Encoding)?;
            let stored = decode_edge(&bytes, dependency_scope(self.branch())?, name)?;
            if &stored != *edge || key != index_key(direction.record(edge), &edge.definition.id) {
                return Err(DependencyError::Encoding.into());
            }
        }
        if count != active.len() {
            return Err(DependencyError::Encoding.into());
        }
        Ok(count)
    }
    pub fn inspect_dependency_graph(
        &self,
        time: &LifecycleReadTime,
        limits: DependencyInspectionLimits,
        cancel: &CancellationToken,
    ) -> Result<DependencyIntegrityReport, TransactionError> {
        self.check_lifecycle_time(time)?;
        if limits.maximum_edges == 0
            || limits.maximum_edges > 8192
            || limits.maximum_index_entries == 0
            || limits.maximum_index_entries > 16384
            || limits.maximum_policy_versions == 0
            || limits.maximum_policy_versions > 65536
            || limits.maximum_bytes == 0
            || limits.maximum_bytes > 67_108_864
        {
            return Err(DependencyError::Limit.into());
        }
        let tree = dependency_root("edges")?;
        let page = snapshot_dependency_keys(
            self.reader,
            self.root(),
            &tree,
            b"",
            None,
            limits.maximum_edges,
            cancel,
        )?;
        if page.more {
            return Err(DependencyError::Limit.into());
        }
        let scope = dependency_scope(self.branch())?;
        let mut edges = Vec::new();
        let mut charged = 0usize;
        for key in page.keys {
            cancel.check()?;
            let name = std::str::from_utf8(&key).map_err(|_| DependencyError::Encoding)?;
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
                .saturating_add(bytes.len().saturating_mul(4))
                .saturating_add(4096);
            if charged > limits.maximum_bytes {
                return Err(DependencyError::Limit.into());
            }
            let edge = decode_edge(&bytes, scope.clone(), name)?;
            if self
                .dependency_policy_version(&edge.definition.id, edge.policy.version(), cancel)?
                .as_ref()
                != Some(&edge)
            {
                return Err(DependencyError::Policy.into());
            }
            edges.try_reserve(1)?;
            edges.push(edge);
        }
        let topology = DependencyTopology::new(&edges, cancel)?;
        let shape = topology.analyze(cancel)?;
        let configured = self.dependency_graph_limits(cancel)?;
        configured.check_shape(shape)?;
        let maximum_affected =
            topology.validate_reservations(configured.maximum_affected, cancel)?;
        let active: BTreeMap<_, _> = edges
            .iter()
            .map(|edge| (edge.definition.id.name(), edge))
            .collect();
        let forward_entries = self.inspect_dependency_index(
            DependencyDirection::Sources,
            &active,
            limits.maximum_index_entries,
            cancel,
        )?;
        let reverse_entries = self.inspect_dependency_index(
            DependencyDirection::Dependents,
            &active,
            limits.maximum_index_entries,
            cancel,
        )?;
        let policies = dependency_root("policies")?;
        let page = snapshot_dependency_keys(
            self.reader,
            self.root(),
            &policies,
            b"",
            None,
            limits.maximum_policy_versions,
            cancel,
        )?;
        if page.more {
            return Err(DependencyError::Limit.into());
        }
        let policy_versions = page.keys.len();
        let mut versions: BTreeMap<String, u64> = BTreeMap::new();
        for key in page.keys {
            cancel.check()?;
            let split = key.len().checked_sub(9).ok_or(DependencyError::Encoding)?;
            if key.get(split) != Some(&0) {
                return Err(DependencyError::Encoding.into());
            }
            let name = std::str::from_utf8(key.get(..split).ok_or(DependencyError::Encoding)?)
                .map_err(|_| DependencyError::Encoding)?;
            let bytes = crate::document_snapshot::snapshot_bytes(
                self.reader,
                self.root(),
                &policies,
                &key,
                65536,
                cancel,
            )?
            .ok_or(DependencyError::Policy)?;
            if charged
                .saturating_add(bytes.len().saturating_mul(4))
                .saturating_add(4096)
                > limits.maximum_bytes
            {
                return Err(DependencyError::Limit.into());
            }
            let edge = decode_edge(&bytes, scope.clone(), name)?;
            let prior = versions.entry(name.into()).or_insert(0);
            if edge.policy.version() != prior.checked_add(1).ok_or(DependencyError::Policy)?
                || key != policy_key(&edge.definition.id, edge.policy.version())
            {
                return Err(DependencyError::Policy.into());
            }
            *prior = edge.policy.version();
        }
        for edge in &edges {
            if versions.get(edge.definition.id.name()) != Some(&edge.policy.version()) {
                return Err(DependencyError::Policy.into());
            }
        }
        let mut report = DependencyIntegrityReport {
            predicates: self.inspect_dependency_predicates(limits, cancel)?,
            shape,
            forward_entries,
            reverse_entries,
            policy_versions,
            missing_source_edges: 0,
            missing_target_edges: 0,
            unsatisfied_edges: 0,
            maximum_affected,
        };
        for edge in &edges {
            if self
                .dependency_document(&edge.definition.source.record, cancel)?
                .is_none()
            {
                report.missing_source_edges += 1;
            }
            if self
                .dependency_document(&edge.definition.target.record, cancel)?
                .is_none()
            {
                report.missing_target_edges += 1;
            }
            if !self
                .evaluate_dependency(&edge.definition.id, time, cancel)?
                .is_satisfied()
            {
                report.unsatisfied_edges += 1;
            }
        }
        Ok(report)
    }
}
