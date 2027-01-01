use crate::{Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyEdge, DependencyError, DependencyState, DependencyTopology, DependencyValue,
};
use std::collections::BTreeSet;
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn reserve_dependency_propagation(
        &mut self,
        edges: &[DependencyEdge],
        updates: &[DependencyState],
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let maximum = self.dependency_graph_limits(cancel)?.maximum_affected;
        let changes = self.changed_dependency_sources(edges, cancel)?;
        let mut affected: BTreeSet<_> = edges
            .iter()
            .filter(|e| changes.iter().any(|c| c.affects(e)))
            .map(|e| e.definition.target.record.clone())
            .collect();
        for reservation in &self.dependency_reservations {
            affected.extend(reservation.targets.iter().cloned());
        }
        let tree = crate::dependency_root("predicates")?;
        let ids: Vec<_> = self
            .writes
            .iter()
            .filter(|w| w.root == tree)
            .map(|w| w.key.clone())
            .collect();
        for key in ids {
            let name = std::str::from_utf8(&key).map_err(|_| DependencyError::Encoding)?;
            let id = orven_dependency::DependencyId::new(
                crate::dependency_scope(self.identity().branch())?,
                name,
            )?;
            let before = crate::DocumentSnapshot::new(self.reader, &self.pin)?
                .dependency_predicate(&id, cancel)?;
            let after = self.dependency_predicate(&id, cancel)?;
            for predicate in before.into_iter().chain(after) {
                affected.insert(predicate.definition.target);
            }
        }
        affected.extend(
            self.dependency_reactivations
                .iter()
                .map(|g| g.record.clone()),
        );
        affected.extend(updates.iter().map(|s| s.record.clone()));
        let topology = DependencyTopology::new(edges, cancel)?;
        let seeds: Vec<_> = affected.iter().cloned().collect();
        affected.extend(topology.reserve_union(&seeds, maximum, cancel)?.records);
        if affected.len() > maximum {
            return Err(DependencyError::FanOut.into());
        }
        let mut bytes = affected.iter().try_fold(0usize, |n, r| {
            r.encode()
                .map(|b| n.saturating_add(b.len().saturating_add(256)))
        })?;
        let mut keys = self.writes.len();
        for state in updates {
            cancel.check()?;
            bytes =
                bytes.saturating_add(state.encode()?.len().saturating_mul(3).saturating_add(512));
            keys = keys.saturating_add(2);
        }
        if keys > self.limits.maximum_keys()
            || self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes()
        {
            return Err(DependencyError::Limit.into());
        }
        self.read_bytes = self.read_bytes.saturating_add(bytes);
        Ok(())
    }
}
