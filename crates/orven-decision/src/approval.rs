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
