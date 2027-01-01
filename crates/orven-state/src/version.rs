use crate::{StateError, StateMachineDefinition, StateMachineId, StateScope, StateValue};
use orven_core::Revision;
use orven_dependency::{DependencyPolicyVersion, DependencyValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateMachineVersion {
    pub definition: StateMachineDefinition,
    pub policy: DependencyPolicyVersion,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateMachineBinding {
    pub id: StateMachineId,
    pub policy: DependencyPolicyVersion,
}
impl StateMachineVersion {
    pub fn new(definition: StateMachineDefinition, revision: Revision) -> Result<Self, StateError> {
        let value = Self {
            definition,
            policy: DependencyPolicyVersion::new(1, revision).map_err(|_| StateError::Invalid)?,
        };
        value.validate()?;
        Ok(value)
    }
    pub fn replacement(
        &self,
        definition: StateMachineDefinition,
        revision: Revision,
    ) -> Result<Self, StateError> {
        self.validate()?;
        if definition.id != self.definition.id {
            return Err(StateError::Scope);
        }
        let value = Self {
            definition,
            policy: self
                .policy
                .next(revision)
                .map_err(|_| StateError::Conflict)?,
        };
        value.validate()?;
        Ok(value)
    }
    pub fn binding(&self) -> StateMachineBinding {
        StateMachineBinding {
            id: self.definition.id.clone(),
            policy: self.policy.clone(),
        }
    }
    pub fn decode_in_scope(bytes: &[u8], scope: StateScope) -> Result<Self, StateError> {
        let mut value = Self::decode(bytes)?;
        value.definition = value.definition.rebind(scope)?;
        Ok(value)
    }
}
impl StateValue for StateMachineVersion {
    const FORMAT: &'static str = "ORVSTATEVERSION1";
    fn validate(&self) -> Result<(), StateError> {
        self.definition.validate()?;
        self.policy.validate().map_err(|_| StateError::Invalid)
    }
}
impl StateMachineBinding {
    pub fn decode_in_scope(bytes: &[u8], scope: StateScope) -> Result<Self, StateError> {
        let mut value = Self::decode(bytes)?;
        value.id = value.id.rebind(scope)?;
        Ok(value)
    }
}
impl StateValue for StateMachineBinding {
    const FORMAT: &'static str = "ORVSTATEBINDING1";
    fn validate(&self) -> Result<(), StateError> {
        self.id.validate()?;
        self.policy.validate().map_err(|_| StateError::Invalid)
    }
}
