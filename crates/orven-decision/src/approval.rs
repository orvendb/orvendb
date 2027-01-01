use crate::DecisionError;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRequirement {
    pub capability: String,
    pub minimum_actors: u8,
    pub exclude_proposer: bool,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalPolicy {
    pub requirements: Vec<ApprovalRequirement>,
    pub distinct_actors: bool,
}
impl Default for ApprovalPolicy {
    fn default() -> Self {
        Self {
            requirements: Vec::new(),
            distinct_actors: true,
        }
    }
}
impl ApprovalPolicy {
    pub fn validate(&self) -> Result<(), DecisionError> {
        if self.requirements.len() > 16 {
            return Err(DecisionError::Limit);
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut total = 0usize;
        for requirement in &self.requirements {
            if requirement.capability.is_empty()
                || requirement.capability.len() > 64
                || !requirement
                    .capability
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
                || !(1..=16).contains(&requirement.minimum_actors)
                || !seen.insert(&requirement.capability)
            {
                return Err(DecisionError::Invalid);
            }
            total += usize::from(requirement.minimum_actors);
        }
        if total > 16 {
            return Err(DecisionError::Limit);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionApproval {
    pub actor: String,
    pub capabilities: Vec<String>,
    pub request_revision: [u8; 16],
    pub revision: [u8; 16],
    pub approved_at: i64,
    pub revoked: Option<[u8; 16]>,
}
impl DecisionApproval {
    pub fn validate(&self, policy: &ApprovalPolicy) -> Result<(), DecisionError> {
        crate::check_actor(&self.actor)?;
        if self.capabilities.is_empty() || self.capabilities.len() > 16 {
            return Err(DecisionError::Invalid);
        }
        let mut seen = std::collections::BTreeSet::new();
        for capability in &self.capabilities {
            if !seen.insert(capability)
                || !policy
                    .requirements
                    .iter()
                    .any(|r| &r.capability == capability)
            {
                return Err(DecisionError::Invalid);
            }
        }
        Ok(())
    }
}
impl ApprovalPolicy {
    pub fn satisfied(
        &self,
        approvals: &[DecisionApproval],
        proposer: &str,
        revision: [u8; 16],
    ) -> Result<bool, DecisionError> {
        self.validate()?;
        if approvals.len() > 64 {
            return Err(DecisionError::Limit);
        }
        let active: Vec<_> = approvals
            .iter()
            .filter(|a| a.revoked.is_none() && a.request_revision == revision)
            .collect();
        for approval in &active {
            approval.validate(self)?;
        }
        let mut actors = std::collections::BTreeSet::new();
        if active.iter().any(|a| !actors.insert(a.actor.as_str())) {
            return Err(DecisionError::Invalid);
        }
        if !self.distinct_actors {
            return Ok(self.requirements.iter().all(|r| {
                active
                    .iter()
                    .filter(|a| {
                        (!r.exclude_proposer || a.actor != proposer)
                            && a.capabilities.contains(&r.capability)
                    })
                    .count()
                    >= usize::from(r.minimum_actors)
            }));
        }
        let slots: Vec<_> = self
            .requirements
            .iter()
            .flat_map(|r| std::iter::repeat_n(r, usize::from(r.minimum_actors)))
            .collect();
        let mut assigned = vec![None; active.len()];
        for slot in 0..slots.len() {
            let mut visited = vec![false; active.len()];
            if !assign_approval(slot, &slots, &active, proposer, &mut assigned, &mut visited)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
fn assign_approval(
    slot: usize,
    slots: &[&ApprovalRequirement],
    approvals: &[&DecisionApproval],
    proposer: &str,
    assigned: &mut [Option<usize>],
    visited: &mut [bool],
) -> Result<bool, DecisionError> {
    let requirement = slots.get(slot).ok_or(DecisionError::Encoding)?;
    for (index, approval) in approvals.iter().enumerate() {
        if *visited.get(index).ok_or(DecisionError::Encoding)?
            || (requirement.exclude_proposer && approval.actor == proposer)
            || !approval.capabilities.contains(&requirement.capability)
        {
            continue;
        }
        *visited.get_mut(index).ok_or(DecisionError::Encoding)? = true;
        let prior = *assigned.get(index).ok_or(DecisionError::Encoding)?;
        if prior.is_none()
            || assign_approval(
                prior.ok_or(DecisionError::Encoding)?,
                slots,
                approvals,
                proposer,
                assigned,
                visited,
            )?
        {
            *assigned.get_mut(index).ok_or(DecisionError::Encoding)? = Some(slot);
            return Ok(true);
        }
    }
    Ok(false)
}
