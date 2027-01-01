use crate::{RecordState, StateError, StateTransitionId, StateValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateAudit {
    #[serde(default)]
    pub simulated: bool,
    pub before: RecordState,
    pub after: RecordState,
    pub rule: Option<StateTransitionId>,
    pub actor: String,
    pub transaction: String,
    pub origin_branch: String,
    pub at_micros: i64,
}
impl StateAudit {
    pub fn decode_in_scope(bytes: &[u8], scope: crate::StateScope) -> Result<Self, StateError> {
        let mut value = Self::decode(bytes)?;
        value.before = RecordState::decode_in_scope(&value.before.encode()?, scope.clone())?;
        value.after = RecordState::decode_in_scope(&value.after.encode()?, scope.clone())?;
        value.rule = value.rule.map(|r| r.rebind(scope)).transpose()?;
        value.validate()?;
        Ok(value)
    }
}
impl StateValue for StateAudit {
    const FORMAT: &'static str = "ORVSTATEAUDIT1";
    fn validate(&self) -> Result<(), StateError> {
        self.before.validate()?;
        self.after.validate()?;
        if self.before.record != self.after.record
            || self.before.revision == self.after.revision
            || self.actor.is_empty()
            || self.actor.len() > 128
            || self.actor.chars().any(char::is_control)
            || self
                .transaction
                .parse::<orven_core::identifier::TransactionId>()
                .is_err()
            || self
                .origin_branch
                .parse::<orven_core::identifier::BranchId>()
                .is_err()
        {
            return Err(StateError::Invalid);
        }
        if let Some(rule) = &self.rule {
            rule.validate()?;
            if rule.machine != self.before.binding.id
                || self.before.binding != self.after.binding
                || rule.from != self.before.state
                || rule.to != self.after.state
            {
                return Err(StateError::Invalid);
            }
        } else if self.before.binding.id != self.after.binding.id
            || self.before.binding.policy.version() >= self.after.binding.policy.version()
        {
            return Err(StateError::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateEvent {
    pub audit: StateAudit,
    pub sequence: u64,
    pub ordinal: u32,
}
impl StateValue for StateEvent {
    const FORMAT: &'static str = "ORVSTATEEVENT1";
    fn validate(&self) -> Result<(), StateError> {
        self.audit.validate()?;
        if self.sequence == 0 || self.ordinal == 0 {
            return Err(StateError::Invalid);
        }
        Ok(())
    }
}
