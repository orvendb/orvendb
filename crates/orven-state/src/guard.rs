use crate::{StateError, StateMachineId};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum StateGuardClause {
    Capability(crate::StateCapability),
    Dependency(orven_dependency::DependencyId),
    Indexed(orven_dependency::DependencyId),
    DeclaredIndexed { minimum: u16 },
    DeclaredDependencies { minimum: u16 },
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
    pub fn rebind(&mut self, scope: crate::StateScope) -> Result<(), StateError> {
        for clause in &mut self.all {
            if let StateGuardClause::Dependency(id) | StateGuardClause::Indexed(id) = clause {
                *id = id.rebind(scope.clone()).map_err(|_| StateError::Scope)?;
            }
        }
        Ok(())
    }

    pub fn validate_for(&self, machine: &StateMachineId) -> Result<(), StateError> {
        use crate::StateValue;
        machine.validate()?;
        if self.all.is_empty() || self.all.len() > 64 {
            return Err(StateError::Limit);
        }
        for clause in &self.all {
            match clause {
                StateGuardClause::Dependency(id) | StateGuardClause::Indexed(id) => {
                    use orven_dependency::DependencyValue;
                    id.validate().map_err(|_| StateError::Scope)?;
                    if id.scope() != machine.scope() {
                        return Err(StateError::Scope);
                    }
                }
                StateGuardClause::DeclaredDependencies { minimum }
                | StateGuardClause::DeclaredIndexed { minimum } => {
                    if *minimum == 0 || *minimum > 64 {
                        return Err(StateError::Limit);
                    }
                }
                StateGuardClause::Capability(c) => c.validate()?,
                StateGuardClause::Field(f) => f.validate()?,
                StateGuardClause::Time(t) => t.validate()?,
                StateGuardClause::Truth(_) => {}
            }
        }
        Ok(())
    }
}
