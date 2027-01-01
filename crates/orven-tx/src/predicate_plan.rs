use crate::{DependencyPredicateObservation, DocumentSnapshot, Transaction, TransactionError};
use orven_core::{RecordReference, cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyCause, DependencyCauseSource, DependencyEdge, DependencyError, DependencyFailure,
    DependencyGraphLimits, DependencyPredicateRequirement, DependencyRecord, DependencyTopology,
};
use std::collections::{BTreeMap, BTreeSet};
pub(crate) struct PredicatePlan {
    pub records: Vec<DependencyRecord>,
    pub links: Vec<(DependencyRecord, DependencyRecord)>,
    pub seeds: BTreeMap<DependencyRecord, Vec<DependencyFailure>>,
}
pub(crate) fn make_predicate_plan(
    edges: &[DependencyEdge],
    observations: &[DependencyPredicateObservation],
    limits: DependencyGraphLimits,
    cancel: &CancellationToken,
) -> Result<PredicatePlan, TransactionError> {
    if edges.len().saturating_add(observations.len()) > limits.maximum_edges {
        return Err(DependencyError::Limit.into());
    }
    let mut records: BTreeSet<_> = edges
        .iter()
        .flat_map(|e| {
            [
                e.definition.source.record.clone(),
                e.definition.target.record.clone(),
            ]
        })
        .collect();
    let mut anchors = BTreeMap::new();
    let mut fan_in = BTreeMap::new();
    let mut fan_out = BTreeMap::new();
    let mut record_fan_out = BTreeMap::new();
    for edge in edges {
        *fan_in
            .entry(edge.definition.target.record.clone())
            .or_insert(0usize) += 1;
        *record_fan_out
            .entry(edge.definition.source.record.clone())
            .or_insert(0usize) += 1;
    }
    let mut memory = 0usize;
    for observed in observations {
        cancel.check()?;
        let d = &observed.predicate.definition;
        memory = memory
            .saturating_add(observed.records.len().saturating_mul(256))
            .saturating_add(4096);
        if memory > 16_777_216 {
            return Err(DependencyError::Limit.into());
        }
        records.insert(d.target.clone());
        *fan_in.entry(d.target.clone()).or_insert(0usize) += 1;
        *fan_out
            .entry(d.source.index.collection()?)
            .or_insert(0usize) += 1;
        match &d.requirement {
            DependencyPredicateRequirement::Absent
            | DependencyPredicateRequirement::Count { .. } => {
                for name in observed.records.keys() {
                    let scope = &d.source.scope;
                    let reference = RecordReference::parse_parts(
                        scope.store(),
                        scope.namespace(),
                        scope.database(),
                        d.source.index.collection()?.as_str(),
                        name,
                    )?;
                    records.insert(DependencyRecord::new(scope.clone(), &reference)?);
                }
            }
            DependencyPredicateRequirement::Field { record } => {
                let scope = &d.source.scope;
                let reference = RecordReference::parse_parts(
                    scope.store(),
                    scope.namespace(),
                    scope.database(),
                    d.source.index.collection()?.as_str(),
                    record,
                )?;
                let source = DependencyRecord::new(scope.clone(), &reference)?;
                records.insert(source.clone());
                anchors.insert(d.id.clone(), source);
            }
        }
    }
    if records.len() > limits.maximum_nodes
        || fan_in.values().any(|n| *n > limits.maximum_fan_in)
        || fan_out.values().any(|n| *n > limits.maximum_fan_out)
        || record_fan_out.iter().any(|(record, n)| {
            n.saturating_add(
                fan_out
                    .iter()
                    .filter(|(collection, _)| collection.as_str() == record.collection())
                    .map(|(_, n)| *n)
                    .sum::<usize>(),
            ) > limits.maximum_fan_out
        })
    {
        return Err(DependencyError::FanOut.into());
    }
    let mut links = BTreeSet::new();
    let mut seeds: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for observed in observations {
        cancel.check()?;
        let p = &observed.predicate;
        let d = &p.definition;
        if let Some(anchor) = anchors.get(&d.id) {
            links.insert((anchor.clone(), d.target.clone()));
        } else {
            let collection = d.source.index.collection()?;
            for source in records
                .iter()
                .filter(|r| r.collection() == collection.as_str())
            {
                links.insert((source.clone(), d.target.clone()));
                if links.len() > limits.maximum_edges {
                    return Err(DependencyError::Limit.into());
                }
            }
        }
        if links.len() > limits.maximum_edges {
            return Err(DependencyError::Limit.into());
        }
        if !observed.is_satisfied() {
            let failure = DependencyFailure {
                edge: d.id.clone(),
                policy: p.policy.clone(),
                source_revision: None,
                reason: observed.reason,
                action: d.on_invalid,
                chain: vec![DependencyCause {
                    edge: d.id.clone(),
                    policy: p.policy.clone(),
                    source: DependencyCauseSource::Predicate(Box::new(d.source.clone())),
                    source_revision: None,
                    reason: observed.reason,
                }],
            };
            seeds.entry(d.target.clone()).or_default().push(failure);
        }
    }
    let records: Vec<_> = records.into_iter().collect();
    let links: Vec<_> = links.into_iter().collect();
    let topology = DependencyTopology::with_evidence(edges, &records, &links, cancel)?;
    limits.check_shape(topology.analyze(cancel)?)?;
    topology.validate_reservations(limits.maximum_affected, cancel)?;
    Ok(PredicatePlan {
        records,
        links,
        seeds,
    })
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn predicate_observations(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyPredicateObservation>, TransactionError> {
        let predicates = self.dependency_predicates(cancel)?;
        let mut result = Vec::new();
        let mut bytes = 0usize;
        for predicate in predicates {
            let observed = self.evaluate_dependency_predicate(&predicate, cancel)?;
            bytes = bytes
                .saturating_add(observed.records.len().saturating_mul(256))
                .saturating_add(4096);
            if bytes > self.limits.maximum_bytes() {
                return Err(DependencyError::Limit.into());
            }
            result.push(observed);
        }
        Ok(result)
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub(crate) fn predicate_observations(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyPredicateObservation>, TransactionError> {
        let predicates = self.dependency_predicates(cancel)?;
        let mut result = Vec::new();
        let mut bytes = 0usize;
        for predicate in predicates {
            let observed = self.evaluate_dependency_predicate(&predicate, cancel)?;
            bytes = bytes
                .saturating_add(observed.records.len().saturating_mul(256))
                .saturating_add(4096);
            if bytes > 16_777_216 {
                return Err(DependencyError::Limit.into());
            }
            result.push(observed);
        }
        Ok(result)
    }
}
