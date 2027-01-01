use crate::{
    DependencyDirection, DependencyOperation, DependencyPredicateObservation,
    DependencyRequirement, DocumentSnapshot, Transaction, TransactionError,
};
use orven_core::{RecordReference, cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyEdge, DependencyError, DependencyPredicate, DependencyPredicateRequirement,
    DependencyRecord,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
#[derive(Clone, Copy)]
pub struct DependencyTraversalLimits {
    pub maximum_depth: usize,
    pub maximum_records: usize,
    pub maximum_edges: usize,
    pub maximum_bytes: usize,
}
impl Default for DependencyTraversalLimits {
    fn default() -> Self {
        Self {
            maximum_depth: 8,
            maximum_records: 256,
            maximum_edges: 512,
            maximum_bytes: 4_194_304,
        }
    }
}
pub struct DependencyTraversal {
    pub root: orven_storage::tree::TreeRoot,
    pub branch: orven_branch::BranchIdentity,
    pub direction: DependencyDirection,
    pub records: Vec<DependencyRecord>,
    pub edges: Vec<DependencyEdge>,
    pub predicates: Vec<DependencyPredicate>,
    pub has_more: bool,
}
type TraversalContents = (
    Vec<DependencyRecord>,
    Vec<DependencyEdge>,
    Vec<DependencyPredicate>,
    bool,
);
fn traverse(
    edges: Vec<DependencyEdge>,
    observations: Vec<DependencyPredicateObservation>,
    start: &DependencyRecord,
    direction: DependencyDirection,
    limits: DependencyTraversalLimits,
    cancel: &CancellationToken,
) -> Result<TraversalContents, TransactionError> {
    use orven_dependency::DependencyValue;
    if limits.maximum_depth > 64
        || limits.maximum_records == 0
        || limits.maximum_records > 4096
        || limits.maximum_edges == 0
        || limits.maximum_edges > 8192
        || limits.maximum_bytes < 1024
        || limits.maximum_bytes > 16_777_216
    {
        return Err(DependencyError::Limit.into());
    }
    let mut seen = BTreeSet::from([start.clone()]);
    let mut queue = VecDeque::from([(start.clone(), 0usize)]);
    let mut selected = BTreeMap::new();
    let mut predicates = BTreeMap::new();
    let mut bytes = start.encode()?.len().saturating_add(256);
    let mut has_more = false;
    while let Some((record, depth)) = queue.pop_front() {
        cancel.check()?;
        let mut neighbors = BTreeSet::new();
        for edge in &edges {
            let matches = match direction {
                DependencyDirection::Sources => edge.definition.target.record == record,
                DependencyDirection::Dependents => edge.definition.source.record == record,
            };
            if !matches {
                continue;
            }
            if depth >= limits.maximum_depth {
                has_more = true;
                continue;
            }
            if !selected.contains_key(&edge.definition.id) {
                bytes = bytes.saturating_add(edge.encode()?.len().saturating_mul(3));
                selected.insert(edge.definition.id.clone(), edge.clone());
            }
            neighbors.insert(match direction {
                DependencyDirection::Sources => edge.definition.source.record.clone(),
                DependencyDirection::Dependents => edge.definition.target.record.clone(),
            });
        }
        for observed in &observations {
            let p = &observed.predicate;
            let d = &p.definition;
            let matches = match direction {
                DependencyDirection::Sources => d.target == record,
                DependencyDirection::Dependents => {
                    d.source.index.collection()?.as_str() == record.collection()
                        && match &d.requirement {
                            DependencyPredicateRequirement::Field { record: r } => {
                                r == record.record()
                            }
                            _ => true,
                        }
                }
            };
            if !matches {
                continue;
            }
            if depth >= limits.maximum_depth {
                has_more = true;
                continue;
            }
            if !predicates.contains_key(&d.id) {
                bytes = bytes.saturating_add(p.encode()?.len().saturating_mul(3));
                predicates.insert(d.id.clone(), p.clone());
            }
            if direction == DependencyDirection::Dependents {
                neighbors.insert(d.target.clone());
            } else {
                let names: Vec<_> = match &d.requirement {
                    DependencyPredicateRequirement::Field { record } => vec![record.clone()],
                    _ => observed.records.keys().cloned().collect(),
                };
                for name in names {
                    let scope = &d.source.scope;
                    let reference = RecordReference::parse_parts(
                        scope.store(),
                        scope.namespace(),
                        scope.database(),
                        d.source.index.collection()?.as_str(),
                        &name,
                    )?;
                    neighbors.insert(DependencyRecord::new(scope.clone(), &reference)?);
                }
            }
        }
        if selected.len().saturating_add(predicates.len()) > limits.maximum_edges
            || bytes > limits.maximum_bytes
        {
            return Err(DependencyError::Limit.into());
        }
        for next in neighbors {
            if !seen.contains(&next) {
                bytes = bytes
                    .saturating_add(next.encode()?.len())
                    .saturating_add(256);
                if seen.len() >= limits.maximum_records || bytes > limits.maximum_bytes {
                    return Err(DependencyError::Limit.into());
                }
                seen.insert(next.clone());
                queue.push_back((next, depth.saturating_add(1)));
            }
        }
    }
    Ok((
        seen.into_iter().collect(),
        selected.into_values().collect(),
        predicates.into_values().collect(),
        has_more,
    ))
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn inspect_dependency_traversal(
        &mut self,
        start: &DependencyRecord,
        direction: DependencyDirection,
        limits: DependencyTraversalLimits,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<DependencyTraversal, TransactionError> {
        start.validate_scope(&crate::dependency_scope(self.identity().branch())?)?;
        self.authorize_dependency(
            DependencyOperation::InspectGraph,
            None,
            Some(start),
            authorize,
        )?;
        let (records, edges, predicates, has_more) = traverse(
            self.dependency_graph_edges(cancel)?,
            self.predicate_observations(cancel)?,
            start,
            direction,
            limits,
            cancel,
        )?;
        Ok(DependencyTraversal {
            root: self.snapshot_root().clone(),
            branch: self.identity().branch().clone(),
            direction,
            records,
            edges,
            predicates,
            has_more,
        })
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn inspect_dependency_traversal(
        &self,
        start: &DependencyRecord,
        direction: DependencyDirection,
        limits: DependencyTraversalLimits,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<DependencyTraversal, TransactionError> {
        start.validate_scope(&crate::dependency_scope(self.branch())?)?;
        if !authorize(&DependencyRequirement {
            operation: DependencyOperation::InspectGraph,
            branch: self.branch().clone(),
            edge: None,
            record: Some(start.clone()),
            collection: Some(start.reference()?.collection().clone()),
        }) {
            return Err(DependencyError::Denied.into());
        }
        let (records, edges, predicates, has_more) = traverse(
            self.dependency_graph_edges(cancel)?,
            self.predicate_observations(cancel)?,
            start,
            direction,
            limits,
            cancel,
        )?;
        Ok(DependencyTraversal {
            root: self.root().clone(),
            branch: self.branch().clone(),
            direction,
            records,
            edges,
            predicates,
            has_more,
        })
    }
}
