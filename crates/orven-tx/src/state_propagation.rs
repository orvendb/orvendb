use crate::{Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{StateError, StateValidityEffect};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn validate_state_transition_sources(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let records: Vec<_> = self
            .state_transitions
            .iter()
            .filter(|t| {
                t.before.machine.definition.transitions.iter().any(|r| {
                    r.id == t.request.transition && r.validity != StateValidityEffect::Preserve
                })
            })
            .map(|t| t.request.record.clone())
            .collect();
        if records.is_empty() {
            return Ok(());
        }
        let edges = self.dependency_graph_edges(cancel)?;
        let predicates = self.dependency_predicates(cancel)?;
        for record in records {
            cancel.check()?;
            for edge in edges
                .iter()
                .filter(|edge| edge.definition.target.record == record)
            {
                if !self
                    .evaluate_dependency(&edge.definition.id, cancel)?
                    .is_satisfied()
                {
                    return Err(StateError::Guard.into());
                }
            }
            for predicate in predicates.iter().filter(|p| p.definition.target == record) {
                if !self
                    .evaluate_dependency_predicate(predicate, cancel)?
                    .is_satisfied()
                {
                    return Err(StateError::Guard.into());
                }
            }
        }
        Ok(())
    }
}
