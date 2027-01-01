use crate::{DecisionError, DecisionId, DecisionScope};
use orven_core::{CollectionId, RecordId};
use orven_dependency::DependencyValue;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSnapshot {
    pub scope: DecisionScope,
    pub snapshot: String,
    pub revision: [u8; 16],
}
impl DecisionSnapshot {
    pub fn validate(&self) -> Result<(), DecisionError> {
        self.scope.validate().map_err(|_| DecisionError::Scope)?;
        self.snapshot
            .parse::<orven_core::identifier::SnapshotId>()
            .map_err(|_| DecisionError::Invalid)?;
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSource {
    pub snapshot: DecisionSnapshot,
    pub collections: Vec<String>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DecisionMutationKind {
    Insert,
    Replace,
    Delete,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionMutation {
    pub kind: DecisionMutationKind,
    pub collection: String,
    pub record: String,
    pub expected: Option<[u8; 16]>,
    pub body: Option<Vec<u8>>,
}
impl DecisionMutation {
    pub fn validate(&self) -> Result<(), DecisionError> {
        self.collection
            .parse::<CollectionId>()
            .map_err(|_| DecisionError::Invalid)?;
        self.record
            .parse::<RecordId>()
            .map_err(|_| DecisionError::Invalid)?;
        match (&self.body, self.kind) {
            (Some(body), DecisionMutationKind::Insert | DecisionMutationKind::Replace) => {
                if body.len() > 262144 {
                    return Err(DecisionError::Limit);
                }
                orven_document::DocumentBody::decode(body, orven_document::ValueLimits::default())
                    .map_err(|_| DecisionError::Invalid)?;
            }
            (None, DecisionMutationKind::Delete) => {}
            _ => return Err(DecisionError::Invalid),
        }
        if matches!(
            self.kind,
            DecisionMutationKind::Replace | DecisionMutationKind::Delete
        ) && self.expected.is_none()
        {
            return Err(DecisionError::Invalid);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRequest {
    #[serde(default)]
    pub approvals: crate::ApprovalPolicy,
    #[serde(default)]
    pub evidence: Vec<crate::DecisionEvidence>,
    pub idempotency_key: String,
    pub deadline: i64,
    pub source: Option<DecisionSource>,
    pub mutations: Vec<DecisionMutation>,
    pub supersedes: Option<DecisionId>,
}
impl DecisionRequest {
    pub fn validate(&self, scope: &DecisionScope) -> Result<(), DecisionError> {
        scope.validate().map_err(|_| DecisionError::Scope)?;
        self.approvals.validate()?;
        if self.evidence.len() > 64 {
            return Err(DecisionError::Limit);
        }
        for evidence in &self.evidence {
            evidence.validate(scope)?;
        }
        if self.idempotency_key.is_empty()
            || self.idempotency_key.len() > 64
            || self.idempotency_key.chars().any(char::is_control)
            || self.mutations.len() > 32
        {
            return Err(DecisionError::Invalid);
        }
        if let Some(source) = &self.source {
            source.snapshot.validate()?;
            if !scope.same_database(&source.snapshot.scope)
                || scope.branch() == source.snapshot.scope.branch()
            {
                return Err(DecisionError::Scope);
            }
            if source.collections.is_empty() || source.collections.len() > 16 {
                return Err(DecisionError::Limit);
            }
            let mut seen = std::collections::BTreeSet::new();
            for collection in &source.collections {
                collection
                    .parse::<CollectionId>()
                    .map_err(|_| DecisionError::Invalid)?;
                if !seen.insert(collection) {
                    return Err(DecisionError::Invalid);
                }
            }
        }
        if self.source.is_none() && self.mutations.is_empty() {
            return Err(DecisionError::Invalid);
        }
        if let Some(previous) = &self.supersedes {
            previous.validate()?;
            if previous.scope() != scope {
                return Err(DecisionError::Scope);
            }
        }
        if self
            .mutations
            .iter()
            .filter_map(|m| m.body.as_ref())
            .map(Vec::len)
            .sum::<usize>()
            > 131072
        {
            return Err(DecisionError::Limit);
        }
        let mut seen = std::collections::BTreeSet::new();
        for mutation in &self.mutations {
            mutation.validate()?;
            if !seen.insert((&mutation.collection, &mutation.record)) {
                return Err(DecisionError::Invalid);
            }
        }
        Ok(())
    }
}

impl DecisionRequest {
    pub fn new(
        idempotency_key: String,
        deadline: i64,
        source: Option<DecisionSource>,
        mutations: Vec<DecisionMutation>,
    ) -> Self {
        Self {
            idempotency_key,
            deadline,
            source,
            mutations,
            supersedes: None,
            evidence: Vec::new(),
            approvals: crate::ApprovalPolicy::default(),
        }
    }
}
