use crate::{StateError, StateMachineId, StateValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StateName(String);
impl StateName {
    pub fn new(name: &str) -> Result<Self, StateError> {
        crate::identity::check_name(name)?;
        Ok(Self(name.into()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn validate(&self) -> Result<(), StateError> {
        crate::identity::check_name(&self.0)
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateDefinition {
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub terminal: bool,
    pub name: StateName,
}
impl StateDefinition {
    pub fn permits_exit(&self, explicit_terminal_exit: bool) -> bool {
        !self.terminal || explicit_terminal_exit
    }
    pub fn terminal(name: &str) -> Result<Self, StateError> {
        Ok(Self {
            name: StateName::new(name)?,
            read_only: false,
            terminal: true,
        })
    }
    pub fn new(name: &str) -> Result<Self, StateError> {
        Ok(Self {
            name: StateName::new(name)?,
            read_only: false,
            terminal: false,
        })
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateMachineDefinition {
    #[serde(default)]
    pub transitions: Vec<crate::StateTransition>,
    pub id: StateMachineId,
    pub states: Vec<StateDefinition>,
    pub initial: StateName,
}
impl StateMachineDefinition {
    pub fn new(
        id: StateMachineId,
        states: Vec<StateDefinition>,
        initial: StateName,
    ) -> Result<Self, StateError> {
        let value = Self {
            transitions: Vec::new(),
            id,
            states,
            initial,
        };
        value.validate()?;
        Ok(value)
    }
    pub fn transition(
        &self,
        id: &crate::StateTransitionId,
        from: &StateName,
    ) -> Result<&crate::StateTransition, StateError> {
        let rejected =
            || StateError::rejected(id, None, crate::StateGuardRejection::IllegalTransition);
        if id.machine != self.id || &id.from != from {
            return Err(rejected());
        }
        let rule = self
            .transitions
            .iter()
            .find(|rule| &rule.id == id)
            .ok_or_else(rejected)?;
        let source = self.state(from).ok_or_else(rejected)?;
        if !source.permits_exit(rule.terminal_exit) {
            return Err(StateError::Terminal);
        }
        Ok(rule)
    }
    pub fn state(&self, name: &StateName) -> Option<&StateDefinition> {
        self.states.iter().find(|s| &s.name == name)
    }
    pub fn rebind(mut self, scope: crate::StateScope) -> Result<Self, StateError> {
        self.validate()?;
        self.id = self.id.rebind(scope.clone())?;
        for transition in &mut self.transitions {
            transition.id = transition.id.clone().rebind(scope.clone())?;
            transition.guard.rebind(scope.clone())?;
        }
        self.validate()?;
        Ok(self)
    }
}
impl StateValue for StateMachineDefinition {
    const FORMAT: &'static str = "ORVSTATEDEFINITION1";
    fn validate(&self) -> Result<(), StateError> {
        if self.states.is_empty() || self.states.len() > 64 {
            return Err(StateError::Limit);
        }
        self.id.validate()?;
        self.initial.validate()?;
        if self.transitions.len() > 256 {
            return Err(StateError::Limit);
        }
        let mut rules = BTreeSet::new();
        for transition in &self.transitions {
            transition.id.validate()?;
            transition.guard.validate_for(&self.id)?;
            if transition.id.machine != self.id || !rules.insert(&transition.id.name) {
                return Err(StateError::Invalid);
            }
            let source = self.state(&transition.id.from).ok_or(StateError::Invalid)?;
            self.state(&transition.id.to).ok_or(StateError::Invalid)?;
            if !source.permits_exit(transition.terminal_exit) {
                return Err(StateError::Terminal);
            }
            if transition.terminal_exit && !source.terminal {
                return Err(StateError::Invalid);
            }
        }
        let mut names = BTreeSet::new();
        for state in &self.states {
            state.name.validate()?;
            if !names.insert(&state.name) {
                return Err(StateError::Invalid);
            }
        }
        if self.state(&self.initial).is_none() {
            return Err(StateError::Invalid);
        }
        Ok(())
    }
}
