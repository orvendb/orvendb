use crate::{DecisionError, DecisionId, DecisionRequest, DecisionSnapshot};
use serde::{Deserialize, Serialize};
pub const MAXIMUM_DECISION_BYTES: usize = 1_048_576;
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRootBinding {
    pub kind: u8,
    pub name: String,
    pub local: [u8; 24],
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRecord {
    #[serde(default)]
    pub stale_reason: Option<crate::DecisionStaleness>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub approvals: Vec<crate::DecisionApproval>,
    pub format: u16,
    pub id: DecisionId,
    pub revision: [u8; 16],
    pub request_revision: [u8; 16],
    pub proposer: String,
    pub created_at: i64,
    pub request: DecisionRequest,
    pub destination_roots: Vec<DecisionRootBinding>,
    pub base: Option<DecisionSnapshot>,
    pub retired: bool,
    pub status: crate::DecisionStatus,
    pub outcome: Option<crate::DecisionOutcome>,
}
impl DecisionRecord {
    pub fn validate(&self) -> Result<(), DecisionError> {
        if (self.status == crate::DecisionStatus::Stale) != self.stale_reason.is_some()
            || self
                .note
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 512 || s.chars().any(char::is_control))
            || (self.status == crate::DecisionStatus::Rejected && self.note.is_none())
        {
            return Err(DecisionError::Encoding);
        }
        if self.format != 1 {
            return Err(DecisionError::Encoding);
        }
        if (self.status == crate::DecisionStatus::Committed) != self.outcome.is_some()
            || (self.retired && !self.status.terminal())
        {
            return Err(DecisionError::Encoding);
        }
        if let Some(outcome) = &self.outcome {
            outcome
                .transaction
                .parse::<orven_core::identifier::TransactionId>()
                .map_err(|_| DecisionError::Encoding)?;
            if outcome.request_revision != self.request_revision || outcome.mutations.len() > 512 {
                return Err(DecisionError::Encoding);
            }
        }
        if self.approvals.len() > 64 {
            return Err(DecisionError::Limit);
        }
        let mut active_actors = std::collections::BTreeSet::new();
        for approval in &self.approvals {
            approval.validate(&self.request.approvals)?;
            if approval.revoked.is_none() && !active_actors.insert(approval.actor.as_str()) {
                return Err(DecisionError::Encoding);
            }
            if approval.approved_at < self.created_at
                || approval.approved_at >= self.request.deadline
            {
                return Err(DecisionError::Encoding);
            }
            if approval.request_revision != self.request_revision {
                return Err(DecisionError::Encoding);
            }
        }
        if matches!(
            self.status,
            crate::DecisionStatus::Approved | crate::DecisionStatus::Committed
        ) && !self.request.approvals.satisfied(
            &self.approvals,
            &self.proposer,
            self.request_revision,
        )? {
            return Err(DecisionError::Encoding);
        }
        self.id.validate()?;
        self.request.validate(self.id.scope())?;
        if self.proposer.is_empty()
            || self.proposer.len() > 128
            || self.proposer.chars().any(char::is_control)
            || self.request.deadline <= self.created_at
            || self.destination_roots.len() > 1024
        {
            return Err(DecisionError::Invalid);
        }
        if self.request.source.is_some() != self.base.is_some() {
            return Err(DecisionError::Invalid);
        }
        if let Some(base) = &self.base {
            base.validate()?;
            if !base.scope.same_database(self.id.scope()) {
                return Err(DecisionError::Scope);
            }
        }
        let mut previous = None;
        for root in &self.destination_roots {
            if root.kind > 2
                || root.name.is_empty()
                || root.name.len() > 128
                || (root.kind == 2 && root.name.starts_with("dc_"))
            {
                return Err(DecisionError::Invalid);
            }
            let key = (root.kind, root.name.as_str());
            if previous.is_some_and(|p| p >= key) {
                return Err(DecisionError::Invalid);
            }
            previous = Some(key);
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<Vec<u8>, DecisionError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|_| DecisionError::Encoding)?;
        if bytes.len() > MAXIMUM_DECISION_BYTES {
            return Err(DecisionError::Limit);
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, DecisionError> {
        if bytes.len() > MAXIMUM_DECISION_BYTES {
            return Err(DecisionError::Limit);
        }
        let record: Self = serde_json::from_slice(bytes).map_err(|_| DecisionError::Encoding)?;
        record.validate()?;
        Ok(record)
    }
}
pub fn fresh_decision_revision() -> Result<[u8; 16], DecisionError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| DecisionError::Invalid)?;
    Ok(bytes)
}

impl DecisionRecord {
    pub fn check_deadline(&self, now: i64) -> Result<(), DecisionError> {
        if now >= self.request.deadline {
            return Err(DecisionError::Expired);
        }
        Ok(())
    }
}
