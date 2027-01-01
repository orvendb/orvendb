use crate::{DecisionError, DecisionScope};
use serde::{Deserialize, Serialize};
pub fn decision_policy_root(root: &str) -> Result<(), DecisionError> {
    if !matches!(
        root,
        "orven_schemas_v1"
            | "lc_policies"
            | "lc_active_policy"
            | "sm_active"
            | "sm_latest"
            | "sm_versions"
            | "sm_retired"
            | "dp_policies"
            | "dp_predicate_policies"
            | "dp_edges"
            | "dp_predicates"
    ) {
        return Err(DecisionError::Invalid);
    }
    Ok(())
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionPolicyEvidence {
    pub scope: DecisionScope,
    pub root: String,
    pub key: Vec<u8>,
    pub expected: Option<Vec<u8>>,
}
impl DecisionPolicyEvidence {
    pub fn validate(&self, scope: &DecisionScope) -> Result<(), DecisionError> {
        if &self.scope != scope {
            return Err(DecisionError::Scope);
        }
        decision_policy_root(&self.root)?;
        if self.key.is_empty()
            || self.key.len() > 768
            || self.expected.as_ref().is_some_and(|v| v.len() > 65536)
        {
            return Err(DecisionError::Limit);
        }
        Ok(())
    }
}
