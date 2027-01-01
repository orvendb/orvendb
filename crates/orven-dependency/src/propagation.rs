use crate::{
    DependencyEdge, DependencyError, DependencyEvaluation, DependencyGraphLimits, DependencyId,
    DependencyInvalidation, DependencyObservation, DependencyPolicyVersion, DependencyRecord,
    DependencyScope, DependencyTopology, DependencyValue,
};
use orven_core::{Revision, cancellation::CancellationToken};
use orven_lifecycle::EffectiveValidity;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyCause {
    pub edge: DependencyId,
    pub policy: DependencyPolicyVersion,
    pub source: crate::DependencyCauseSource,
    pub source_revision: Option<[u8; 16]>,
    pub reason: DependencyEvaluation,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyFailure {
    pub edge: DependencyId,
    pub policy: DependencyPolicyVersion,
    pub source_revision: Option<[u8; 16]>,
    pub reason: DependencyEvaluation,
    pub action: DependencyInvalidation,
    pub chain: Vec<DependencyCause>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyState {
    pub record: DependencyRecord,
    pub action: DependencyInvalidation,
    pub revision: [u8; 16],
    pub failures: Vec<DependencyFailure>,
}
impl DependencyState {
    pub fn status(&self) -> EffectiveValidity {
        self.action.validity()
    }
    pub fn decode_in_scope(bytes: &[u8], scope: DependencyScope) -> Result<Self, DependencyError> {
        let mut state = Self::decode(bytes)?;
        state.record = state.record.rebind(scope.clone())?;
        for failure in &mut state.failures {
            failure.edge = failure.edge.rebind(scope.clone())?;
            for cause in &mut failure.chain {
                cause.edge = cause.edge.rebind(scope.clone())?;
                cause.source = cause.source.rebind(scope.clone())?;
            }
        }
        state.validate()?;
        Ok(state)
    }
}
impl DependencyValue for DependencyState {
    const FORMAT: &'static str = "ORVDEPSTATE3";
    fn validate(&self) -> Result<(), DependencyError> {
        self.record.validate()?;
        if self.revision == [0; 16] || self.failures.is_empty() || self.failures.len() > 256 {
            return Err(DependencyError::Invalid);
        }
        let mut previous = None;
        for failure in &self.failures {
            if self.action.combine(failure.action) != self.action {
                return Err(DependencyError::Invalid);
            }
            failure.edge.validate()?;
            failure.policy.validate()?;
            if failure.edge.scope() != self.record.scope()
                || failure.reason.is_satisfied()
                || failure.source_revision == Some([0; 16])
                || previous.is_some_and(|id| id >= &failure.edge)
            {
                return Err(DependencyError::Invalid);
            }
            if failure.chain.is_empty() || failure.chain.len() > 64 {
                return Err(DependencyError::Depth);
            }
            let mut seen = std::collections::BTreeSet::new();
            for cause in &failure.chain {
                cause.edge.validate()?;
                cause.policy.validate()?;
                cause.source.validate_scope(self.record.scope())?;
                if cause.edge.scope() != self.record.scope()
                    || cause.reason.is_satisfied()
                    || cause.source_revision == Some([0; 16])
                    || !seen.insert(&cause.edge)
                {
                    return Err(DependencyError::Invalid);
                }
            }
            let last = failure.chain.last().ok_or(DependencyError::Invalid)?;
            if last.edge != failure.edge
                || last.policy != failure.policy
                || last.reason != failure.reason
                || last.source_revision != failure.source_revision
            {
                return Err(DependencyError::Invalid);
            }
            previous = Some(&failure.edge);
        }
        Ok(())
    }
}
pub struct DependencyNode {
    pub rank: usize,
    pub observation: DependencyObservation,
    pub previous: Option<DependencyState>,
    pub failures: Vec<DependencyFailure>,
}
impl DependencyNode {
    pub fn action(&self) -> DependencyInvalidation {
        self.failures.iter().fold(
            self.previous
                .as_ref()
                .map_or(DependencyInvalidation::Invalidate, |s| s.action),
            |a, f| a.combine(f.action),
        )
    }
    pub fn status(&self) -> Option<EffectiveValidity> {
        let base = self.observation.validity?;
        if !base.is_active() {
            return Some(base);
        }
        if self.previous.is_some() || !self.failures.is_empty() {
            return Some(self.action().validity());
        }
        Some(base)
    }
}
pub fn evaluate_dependency_graph<E: From<DependencyError>>(
    edges: &[DependencyEdge],
    limits: DependencyGraphLimits,
    cancel: &CancellationToken,
    observe: impl FnMut(
        &DependencyRecord,
    ) -> Result<(DependencyObservation, Option<DependencyState>), E>,
) -> Result<BTreeMap<DependencyRecord, DependencyNode>, E> {
    evaluate_dependency_graph_seeded(edges, &[], &[], &BTreeMap::new(), limits, cancel, observe)
}
pub fn evaluate_dependency_graph_seeded<E: From<DependencyError>>(
    edges: &[DependencyEdge],
    records: &[DependencyRecord],
    links: &[(DependencyRecord, DependencyRecord)],
    seeds: &BTreeMap<DependencyRecord, Vec<DependencyFailure>>,
    limits: DependencyGraphLimits,
    cancel: &CancellationToken,
    mut observe: impl FnMut(
        &DependencyRecord,
    ) -> Result<(DependencyObservation, Option<DependencyState>), E>,
) -> Result<BTreeMap<DependencyRecord, DependencyNode>, E> {
    cancel.check().map_err(|_| DependencyError::Cancelled)?;
    limits.validate()?;
    if edges.len() > limits.maximum_edges {
        return Err(DependencyError::Limit.into());
    }
    let mut working_bytes = 0usize;
    for edge in edges {
        cancel.check().map_err(|_| DependencyError::Cancelled)?;
        working_bytes = working_bytes
            .saturating_add(edge.encode()?.len().saturating_mul(3).saturating_add(1024));
        if working_bytes > 67_108_864 {
            return Err(DependencyError::Limit.into());
        }
    }
    let topology = DependencyTopology::with_evidence(edges, records, links, cancel)?;
    limits.check_shape(topology.analyze(cancel)?)?;
    let mut incoming: BTreeMap<&DependencyRecord, Vec<&DependencyEdge>> = BTreeMap::new();
    for edge in edges {
        incoming
            .entry(&edge.definition.target.record)
            .or_default()
            .push(edge);
    }
    for list in incoming.values_mut() {
        list.sort_by_key(|e| &e.definition.id);
    }
    let mut result: BTreeMap<DependencyRecord, DependencyNode> = BTreeMap::new();
    for (rank, record) in topology.topological_order(cancel)?.into_iter().enumerate() {
        cancel.check().map_err(|_| DependencyError::Cancelled)?;
        let (observation, previous) = observe(&record)?;
        if observation.present != observation.revision.is_some()
            || (observation.present && observation.validity.is_none())
        {
            return Err(DependencyError::Evidence.into());
        }
        if let Some(state) = &previous {
            state.validate()?;
            if state.record != record {
                return Err(DependencyError::Scope.into());
            }
            working_bytes = working_bytes.saturating_add(state.encode()?.len().saturating_mul(3));
        }
        let mut failures = seeds.get(&record).cloned().unwrap_or_default();
        for edge in incoming.get(&record).into_iter().flatten() {
            let source = result
                .get(&edge.definition.source.record)
                .ok_or(DependencyError::Evidence)?;
            let reason = edge.definition.conditions.evaluate(
                &edge.definition.source,
                DependencyObservation {
                    validity: source.status(),
                    ..source.observation
                },
            )?;
            if !reason.is_satisfied() {
                let upstream = source
                    .failures
                    .first()
                    .or_else(|| source.previous.as_ref().and_then(|s| s.failures.first()));
                let mut chain = if reason == DependencyEvaluation::IneffectiveSource
                    && source
                        .observation
                        .validity
                        .is_some_and(EffectiveValidity::is_active)
                {
                    upstream.map_or_else(Vec::new, |f| f.chain.clone())
                } else {
                    Vec::new()
                };
                chain.push(DependencyCause {
                    edge: edge.definition.id.clone(),
                    policy: edge.policy.clone(),
                    source: edge.definition.source.record.clone().into(),
                    source_revision: source.observation.revision.map(Revision::to_bytes),
                    reason,
                });
                if chain.len() > limits.maximum_depth {
                    return Err(DependencyError::Depth.into());
                }
                failures.push(DependencyFailure {
                    edge: edge.definition.id.clone(),
                    policy: edge.policy.clone(),
                    source_revision: source.observation.revision.map(Revision::to_bytes),
                    reason,
                    action: edge.definition.on_invalid,
                    chain,
                });
            }
        }
        failures.sort_by(|a, b| a.edge.cmp(&b.edge));
        working_bytes = working_bytes
            .saturating_add(
                serde_json::to_vec(&failures)
                    .map_err(|_| DependencyError::Encoding)?
                    .len()
                    .saturating_mul(3),
            )
            .saturating_add(4096);
        if working_bytes > 67_108_864 {
            return Err(DependencyError::Limit.into());
        }
        result.insert(
            record,
            DependencyNode {
                rank,
                observation,
                previous,
                failures,
            },
        );
    }
    Ok(result)
}
