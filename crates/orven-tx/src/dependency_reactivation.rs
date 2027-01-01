use crate::{
    DependencyOperation, DependencyRequirement, Transaction, TransactionError,
    dependency_state::state_key,
    dependency_storage::{dependency_root, dependency_scope},
};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_dependency::{DependencyEdge, DependencyError, DependencyRecord, DependencyValue};
use std::collections::BTreeSet;
pub(crate) struct DependencyReactivation {
    predicates: Vec<crate::DependencyPredicateObservation>,
    pub(crate) record: DependencyRecord,
    document: Revision,
    edges: Vec<DependencyEdge>,
    sources: Vec<(DependencyRecord, Option<Revision>)>,
}
fn required_edges(
    edges: Vec<DependencyEdge>,
    target: &DependencyRecord,
    cancel: &CancellationToken,
) -> Result<Vec<DependencyEdge>, TransactionError> {
    let mut required = BTreeSet::from([target.clone()]);
    loop {
        cancel.check()?;
        let previous = required.len();
        for edge in &edges {
            if required.contains(&edge.definition.target.record) {
                required.insert(edge.definition.source.record.clone());
            }
        }
        if required.len() == previous {
            break;
        }
    }
    Ok(edges
        .into_iter()
        .filter(|e| required.contains(&e.definition.target.record))
        .collect())
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn reactivate_dependency(
        mut self,
        record: &DependencyRecord,
        expected: Revision,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<Self, TransactionError> {
        record.validate_scope(&dependency_scope(self.identity().branch())?)?;
        self.authorize_dependency(
            DependencyOperation::Reactivate,
            None,
            Some(record),
            authorize,
        )?;
        self.authorize_dependency(DependencyOperation::InspectGraph, None, None, authorize)?;
        let state = self
            .dependency_state(record, cancel)?
            .ok_or(DependencyError::Missing)?;
        if state.revision != expected.to_bytes() {
            return Err(DependencyError::Conflict.into());
        }
        let all_edges = self.dependency_graph_edges(cancel)?;
        let edges = required_edges(all_edges, record, cancel)?;
        for edge in &edges {
            self.authorize_dependency(
                DependencyOperation::ReadSource,
                Some(&edge.definition.id),
                Some(&edge.definition.source.record),
                authorize,
            )?;
        }
        let mut predicate_evidence = self.predicate_observations(cancel)?;
        for observed in &mut predicate_evidence {
            self.authorize_dependency_predicate(
                DependencyOperation::ReadSource,
                &observed.predicate.definition,
                authorize,
            )?;
            observed.examined = 0;
        }
        let evaluated = self.dependency_graph_evaluation(cancel)?;
        let reference = record.reference()?;
        let document = self
            .document(
                reference.collection(),
                reference.record(),
                orven_document::ValueLimits::default(),
                cancel,
            )?
            .ok_or(DependencyError::Missing)?
            .revision();
        if !self
            .base_lifecycle_status(reference.collection(), reference.record(), cancel)?
            .is_some_and(orven_lifecycle::EffectiveValidity::is_active)
            || evaluated
                .get(record)
                .is_some_and(|n| !n.failures.is_empty())
        {
            return Err(DependencyError::Evidence.into());
        }
        let sources: Vec<_> = edges
            .iter()
            .map(|e| {
                let r = &e.definition.source.record;
                evaluated
                    .get(r)
                    .map(|n| (r.clone(), n.observation.revision))
                    .ok_or(DependencyError::Evidence)
            })
            .collect::<Result<_, _>>()?;
        let bytes = edges.iter().try_fold(
            predicate_evidence.iter().fold(1024usize, |n, o| {
                n.saturating_add(o.records.len().saturating_mul(256))
                    .saturating_add(4096)
            }),
            |n, e| {
                e.encode()
                    .map(|b| n.saturating_add(b.len().saturating_mul(3)))
            },
        )?;
        if self.dependency_reactivations.len() >= self.limits.maximum_keys()
            || self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes()
        {
            return Err(DependencyError::Limit.into());
        }
        self.dependency_reactivations.try_reserve(1)?;
        self.read_bytes = self.read_bytes.saturating_add(bytes);
        self.dependency_reactivations.push(DependencyReactivation {
            predicates: predicate_evidence,
            record: record.clone(),
            document,
            edges,
            sources,
        });
        self.append_dependency_event(Some(state), None, cancel)?;
        self.stage_internal(
            &dependency_root("states")?,
            &state_key(record),
            None,
            cancel,
        )?;
        Ok(self)
    }
    pub(crate) fn validate_dependency_reactivations(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        for guard in std::mem::take(&mut self.dependency_reactivations) {
            cancel.check()?;
            let mut predicates = self.predicate_observations(cancel)?;
            for observed in &mut predicates {
                observed.examined = 0;
            }
            if predicates != guard.predicates {
                return Err(DependencyError::Evidence.into());
            }
            let current =
                required_edges(self.dependency_graph_edges(cancel)?, &guard.record, cancel)?;
            if current != guard.edges {
                return Err(DependencyError::Policy.into());
            }
            let evaluated = self.dependency_graph_evaluation(cancel)?;
            let reference = guard.record.reference()?;
            let document = self
                .document(
                    reference.collection(),
                    reference.record(),
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
                .ok_or(DependencyError::Evidence)?;
            if document.revision() != guard.document
                || !self
                    .dependency_validity(&guard.record, cancel)?
                    .is_some_and(orven_lifecycle::EffectiveValidity::is_active)
            {
                return Err(DependencyError::Evidence.into());
            }
            for (source, revision) in guard.sources {
                if evaluated.get(&source).and_then(|n| n.observation.revision) != revision {
                    return Err(DependencyError::Evidence.into());
                }
            }
        }
        Ok(())
    }
}
