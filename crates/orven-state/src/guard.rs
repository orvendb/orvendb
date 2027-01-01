use crate::{StateError, StateMachineId};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum StateGuardClause {
    Time(crate::StateTimeGuard),
    Field(crate::StateFieldGuard),
    Truth(bool),
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateGuard {
    pub all: Vec<StateGuardClause>,
}
impl Default for StateGuard {
    fn default() -> Self {
        Self {
            all: vec![StateGuardClause::Truth(true)],
        }
    }
}
impl StateGuard {
    pub fn validate_for(&self, machine: &StateMachineId) -> Result<(), StateError> {
        use crate::StateValue;
        machine.validate()?;
        if self.all.is_empty() || self.all.len() > 64 {
            return Err(StateError::Limit);
        }
        for clause in &self.all {
            match clause {
                StateGuardClause::Field(f) => f.validate()?,
                StateGuardClause::Time(t) => t.validate()?,
                StateGuardClause::Truth(_) => {}
            }
        }
        Ok(())
    }
}
