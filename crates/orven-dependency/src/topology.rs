use crate::{DependencyEdge, DependencyError, DependencyRecord, DependencyValue};
use orven_core::cancellation::CancellationToken;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DependencyGraphShape {
    pub nodes: usize,
    pub edges: usize,
    pub maximum_depth: usize,
    pub maximum_fan_out: usize,
    pub maximum_fan_in: usize,
}
pub struct DependencyTopology {
    pub(crate) outgoing: BTreeMap<DependencyRecord, BTreeSet<DependencyRecord>>,
    incoming: BTreeMap<DependencyRecord, usize>,
    shape: DependencyGraphShape,
}
impl DependencyTopology {
    pub fn new(
        edges: &[DependencyEdge],
        cancel: &CancellationToken,
    ) -> Result<Self, DependencyError> {
        cancel.check().map_err(|_| DependencyError::Cancelled)?;
        if edges.len() > 8192 {
            return Err(DependencyError::Limit);
        }
        let mut outgoing: BTreeMap<DependencyRecord, BTreeSet<DependencyRecord>> = BTreeMap::new();
        let mut incoming = BTreeMap::new();
        let mut ids = BTreeSet::new();
        let mut fan_out = BTreeMap::new();
        let mut fan_in = BTreeMap::new();
        let scope = edges.first().map(|e| e.definition.id.scope());
        for edge in edges {
            cancel.check().map_err(|_| DependencyError::Cancelled)?;
            edge.validate()?;
            if Some(edge.definition.id.scope()) != scope {
                return Err(DependencyError::Scope);
            }
            if !ids.insert(edge.definition.id.clone()) {
                return Err(DependencyError::Conflict);
            }
            let source = &edge.definition.source.record;
            let target = &edge.definition.target.record;
            outgoing.entry(target.clone()).or_default();
            incoming.entry(source.clone()).or_insert(0);
            if outgoing
                .entry(source.clone())
                .or_default()
                .insert(target.clone())
            {
                *incoming.entry(target.clone()).or_insert(0) += 1;
            }
            *fan_out.entry(source.clone()).or_insert(0usize) += 1;
            *fan_in.entry(target.clone()).or_insert(0usize) += 1;
            if outgoing.len() > 4096 {
                return Err(DependencyError::Limit);
            }
        }
        let shape = DependencyGraphShape {
            nodes: outgoing.len(),
            edges: edges.len(),
            maximum_depth: 0,
            maximum_fan_out: fan_out.into_values().max().unwrap_or(0),
            maximum_fan_in: fan_in.into_values().max().unwrap_or(0),
        };
        Ok(Self {
            outgoing,
            incoming,
            shape,
        })
    }
    fn ordered_shape(
        &self,
        cancel: &CancellationToken,
    ) -> Result<(Vec<DependencyRecord>, DependencyGraphShape), DependencyError> {
        cancel.check().map_err(|_| DependencyError::Cancelled)?;
        let mut pending = self.incoming.clone();
        let mut ready: BTreeSet<_> = pending
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(r, _)| r.clone())
            .collect();
        let mut depths = BTreeMap::new();
        let mut order = Vec::new();
        let mut visited = 0;
        let mut result = self.shape;
        while let Some(source) = ready.pop_first() {
            cancel.check().map_err(|_| DependencyError::Cancelled)?;
            visited += 1;
            order.push(source.clone());
            let depth = *depths.get(&source).unwrap_or(&0usize);
            for target in self
                .outgoing
                .get(&source)
                .ok_or(DependencyError::Encoding)?
            {
                let next = depth.checked_add(1).ok_or(DependencyError::Limit)?;
                let target_depth = depths.entry(target.clone()).or_insert(0usize);
                *target_depth = (*target_depth).max(next);
                result.maximum_depth = result.maximum_depth.max(next);
                let count = pending.get_mut(target).ok_or(DependencyError::Encoding)?;
                *count = count.checked_sub(1).ok_or(DependencyError::Encoding)?;
                if *count == 0 {
                    ready.insert(target.clone());
                }
            }
        }
        if visited != self.shape.nodes {
            return Err(DependencyError::Cycle);
        }
        Ok((order, result))
    }
    pub fn analyze(
        &self,
        cancel: &CancellationToken,
    ) -> Result<DependencyGraphShape, DependencyError> {
        Ok(self.ordered_shape(cancel)?.1)
    }
    pub fn topological_order(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyRecord>, DependencyError> {
        Ok(self.ordered_shape(cancel)?.0)
    }
}
