use crate::{StateError, StateMachineBinding, StateMachineVersion, StateName, StateValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateMigration {
    pub from: StateMachineBinding,
    pub to: StateMachineBinding,
    pub states: BTreeMap<StateName, StateName>,
}
impl StateValue for StateMigration {
    const FORMAT: &'static str = "ORVSTATEMIGRATION1";
    fn validate(&self) -> Result<(), StateError> {
        self.from.validate()?;
        self.to.validate()?;
        if self.from.id != self.to.id
            || self.from.policy.version() >= self.to.policy.version()
            || self.states.is_empty()
            || self.states.len() > 64
        {
            return Err(StateError::Invalid);
        }
        for (from, to) in &self.states {
            from.validate()?;
            to.validate()?;
        }
        Ok(())
    }
}
impl StateMigration {
    pub fn validate_versions(
        &self,
        from: &StateMachineVersion,
        to: &StateMachineVersion,
    ) -> Result<(), StateError> {
        self.validate()?;
        from.validate()?;
        to.validate()?;
        if from.binding() != self.from
            || to.binding() != self.to
            || self.states.len() != from.definition.states.len()
        {
            return Err(StateError::Conflict);
        }
        for state in &from.definition.states {
            let mapped = self.states.get(&state.name).ok_or(StateError::Invalid)?;
            to.definition.state(mapped).ok_or(StateError::Invalid)?;
        }
        Ok(())
    }
}
