use crate::{Transaction, TransactionError, dependency_storage::dependency_scope};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{DependencyEdge, DependencyId, DependencyTopology};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn dependency_graph_edges(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyEdge>, TransactionError> {
        let ids = self.dependency_edge_ids(16384, cancel)?;
        let mut edges = Vec::new();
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
        let shape = DependencyTopology::new(&edges, cancel)?.analyze(cancel)?;
        self.dependency_graph_limits(cancel)?.check_shape(shape)?;
        Ok(())
    }
}
