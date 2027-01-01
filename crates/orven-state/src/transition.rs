use crate::{StateError, StateMachineId, StateName, StateScope, StateValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateTransitionId {
    pub machine: StateMachineId,
    pub name: String,
    pub from: StateName,
    pub to: StateName,
}
impl StateTransitionId {
    pub fn new(
        machine: StateMachineId,
        name: &str,
        from: StateName,
        to: StateName,
    ) -> Result<Self, StateError> {
        let id = Self {
            machine,
            name: name.into(),
            from,
            to,
        };
        id.validate()?;
        Ok(id)
    }
    pub fn rebind(mut self, scope: StateScope) -> Result<Self, StateError> {
        self.validate()?;
        self.machine = self.machine.rebind(scope)?;
        Ok(self)
    }
}
impl StateValue for StateTransitionId {
    const FORMAT: &'static str = "ORVSTATETRANSITIONID1";
    fn validate(&self) -> Result<(), StateError> {
        self.machine.validate()?;
        crate::identity::check_name(&self.name)?;
        self.from.validate()?;
        self.to.validate()
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum StateValidityEffect {
    #[default]
    Preserve,
    Suspend,
    Expire,
    Archive,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateTransition {
    #[serde(default)]
    pub validity: StateValidityEffect,
    #[serde(default)]
    pub guard: crate::StateGuard,
    pub id: StateTransitionId,
    #[serde(default)]
    pub terminal_exit: bool,
}
impl StateTransition {
    pub fn new(id: StateTransitionId) -> Result<Self, StateError> {
        id.validate()?;
        Ok(Self {
            validity: StateValidityEffect::Preserve,
            guard: crate::StateGuard::default(),
            id,
            terminal_exit: false,
        })
    }
}
