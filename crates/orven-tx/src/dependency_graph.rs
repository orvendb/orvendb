use crate::dependency_storage::{dependency_root, snapshot_dependency_keys};
use crate::{Transaction, TransactionError, dependency_storage::dependency_scope};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::DependencyError;
use orven_dependency::{DependencyEdge, DependencyId, DependencyTopology, DependencyValue};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn dependency_graph_edges(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyEdge>, TransactionError> {
        let ids = self.dependency_edge_ids(16384, cancel)?;
        let mut edges = Vec::new();
        let mut bytes = 0usize;
        for id in ids {
            cancel.check()?;
            if let Some(edge) = self.dependency_edge(&id, cancel)? {
                if self
                    .dependency_policy_version(&id, edge.policy.version(), cancel)?
                    .as_ref()
                    != Some(&edge)
                {
                    return Err(orven_dependency::DependencyError::Policy.into());
                }
                bytes = bytes.saturating_add(edge.encode()?.len().saturating_mul(3));
                if bytes > self.limits.maximum_bytes() {
                    return Err(orven_dependency::DependencyError::Limit.into());
                }
                edges.try_reserve(1)?;
                edges.push(edge);
            }
        }
        Ok(edges)
    }
    pub(crate) fn check_dependency_change(
        &mut self,
        before: Option<&DependencyId>,
        after: Option<&DependencyEdge>,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let previous = before
            .map(|id| self.dependency_edge(id, cancel))
            .transpose()?
            .flatten();
        let mut edges = self.dependency_graph_edges(cancel)?;
        if let Some(before) = before {
            edges.retain(|e| &e.definition.id != before);
        }
        if let Some(after) = after {
            after
                .definition
                .validate_for(&dependency_scope(self.identity().branch())?)?;
            edges.try_reserve(1)?;
            edges.push(after.clone());
        }
        let topology = DependencyTopology::new(&edges, cancel)?;
        let shape = topology.analyze(cancel)?;
        let limits = self.dependency_graph_limits(cancel)?;
        limits.check_shape(shape)?;
        topology.validate_reservations(limits.maximum_affected, cancel)?;
        let mut targets = std::collections::BTreeSet::new();
        let mut seeds = std::collections::BTreeSet::new();
        for edge in previous.iter().chain(after) {
            targets.insert(edge.definition.target.record.clone());
            seeds.insert(edge.definition.source.record.clone());
            seeds.insert(edge.definition.target.record.clone());
        }
        let id = after.map(|e| &e.definition.id).or(before);
        if let Some(existing) = self
            .dependency_reservations
            .iter()
            .find(|r| Some(&r.edge) == id)
        {
            seeds.extend(existing.seeds.iter().cloned());
            targets.extend(existing.targets.iter().cloned());
        }
        let seeds: Vec<_> = seeds.into_iter().collect();
        let targets: Vec<_> = targets.into_iter().collect();
        let mut affected: std::collections::BTreeSet<_> = targets.iter().cloned().collect();
        affected.extend(
            topology
                .reserve_union(&seeds, limits.maximum_affected, cancel)?
                .records,
        );
        if affected.len() > limits.maximum_affected {
            return Err(orven_dependency::DependencyError::FanOut.into());
        }
        if let Some(id) = after.map(|e| &e.definition.id).or(before) {
            let bytes = affected
                .iter()
                .chain(seeds.iter())
                .chain(targets.iter())
                .fold(1024usize, |sum, r| {
                    sum.saturating_add(r.collection().len())
                        .saturating_add(r.record().len())
                        .saturating_add(1024)
                });
            if self.tracked_bytes().saturating_add(bytes) > self.limits().maximum_bytes()
                || self.dependency_reservations.len() >= self.limits().maximum_keys()
            {
                return Err(orven_dependency::DependencyError::Limit.into());
            }
            self.dependency_reservations.try_reserve(1)?;
            self.read_bytes += bytes;
            self.dependency_reservations.retain(|r| &r.edge != id);
            self.dependency_reservations
                .push(crate::DependencyReservation {
                    seeds,
                    targets,
                    edge: id.clone(),
                    affected: affected.into_iter().collect(),
                    shape,
                });
        }
        Ok(())
    }
}

impl<R: PageReader + ?Sized> crate::DocumentSnapshot<'_, '_, R> {
    pub(crate) fn dependency_graph_edges(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyEdge>, TransactionError> {
        let keys = snapshot_dependency_keys(
            self.reader,
            self.root(),
            &dependency_root("edges")?,
            b"",
            None,
            8192,
            cancel,
        )?;
        if keys.more {
            return Err(DependencyError::Limit.into());
        }
        let scope = dependency_scope(self.branch())?;
        let mut edges = Vec::new();
        let mut bytes = 0usize;
        for key in keys.keys {
            let name = std::str::from_utf8(&key).map_err(|_| DependencyError::Encoding)?;
            let id = DependencyId::new(scope.clone(), name)?;
            let edge = self
                .dependency_edge(&id, cancel)?
                .ok_or(DependencyError::Encoding)?;
            if self
                .dependency_policy_version(&id, edge.policy.version(), cancel)?
                .as_ref()
                != Some(&edge)
            {
                return Err(DependencyError::Policy.into());
            }
            bytes = bytes.saturating_add(edge.encode()?.len().saturating_mul(3));
            if bytes > 67_108_864 {
                return Err(DependencyError::Limit.into());
            }
            edges.push(edge);
        }
        Ok(edges)
    }
}
