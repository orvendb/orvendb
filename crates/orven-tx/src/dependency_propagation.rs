use crate::{
    Transaction, TransactionError, dependency_state::state_key, dependency_storage::dependency_root,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyError, DependencyObservation, DependencyState, DependencyValue,
    evaluate_dependency_graph_seeded,
};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn dependency_graph_evaluation(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<
        std::collections::BTreeMap<
            orven_dependency::DependencyRecord,
            orven_dependency::DependencyNode,
        >,
        TransactionError,
    > {
        let edges = self.dependency_graph_edges(cancel)?;
        let limits = self.dependency_graph_limits(cancel)?;
        let observations = self.predicate_observations(cancel)?;
        let plan =
            crate::predicate_plan::make_predicate_plan(&edges, &observations, limits, cancel)?;
        evaluate_dependency_graph_seeded(
            &edges,
            &plan.records,
            &plan.links,
            &plan.seeds,
            limits,
            cancel,
            |record| {
                let reference = record.reference()?;
                let present = self
                    .collection(
                        orven_catalog::CollectionSelector::Id(reference.collection()),
                        cancel,
                    )?
                    .is_some();
                let document = if present {
                    self.document(
                        reference.collection(),
                        reference.record(),
                        orven_document::ValueLimits::default(),
                        cancel,
                    )?
                } else {
                    None
                };
                let validity = if present {
                    self.base_lifecycle_status(reference.collection(), reference.record(), cancel)?
                } else {
                    None
                };
                Ok((
                    DependencyObservation {
                        present: document.is_some(),
                        revision: document.as_ref().map(|d| d.revision()),
                        validity,
                    },
                    self.dependency_state(record, cancel)?,
                ))
            },
        )
    }
    pub(crate) fn propagate_dependencies(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let evaluated = self.dependency_graph_evaluation(cancel)?;
        let edges = self.dependency_graph_edges(cancel)?;
        let mut ordered: Vec<_> = evaluated.into_iter().collect();
        ordered.sort_by_key(|(_, node)| node.rank);
        let maximum = self.dependency_graph_limits(cancel)?.maximum_affected;
        let mut updates = Vec::new();
        for (record, node) in ordered {
            if !node.observation.present
                || node.failures.is_empty()
                || node
                    .previous
                    .as_ref()
                    .is_some_and(|s| s.failures == node.failures)
            {
                continue;
            }
            updates.push(DependencyState {
                action: node.action(),
                record,
                revision: crate::catalog::catalog_revision()?.to_bytes(),
                failures: node.failures,
            });
            if updates.len() > maximum {
                return Err(DependencyError::FanOut.into());
            }
        }
        self.reserve_dependency_propagation(&edges, &updates, cancel)?;
        for state in updates {
            let previous = self.dependency_state(&state.record, cancel)?;
            self.append_dependency_event(previous, Some(state.clone()), cancel)?;
            self.stage_internal(
                &dependency_root("states")?,
                &state_key(&state.record),
                Some(&state.encode()?),
                cancel,
            )?;
        }
        Ok(())
    }
}
