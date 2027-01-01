use crate::{StateError, StateMachineBinding, StateScope, StateValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateRetirement {
    pub binding: StateMachineBinding,
    pub revision: [u8; 16],
}
impl StateRetirement {
    pub fn decode_in_scope(bytes: &[u8], scope: StateScope) -> Result<Self, StateError> {
        let mut value = Self::decode(bytes)?;
        value.binding.id = value.binding.id.rebind(scope)?;
        Ok(value)
    }
}
impl StateValue for StateRetirement {
    const FORMAT: &'static str = "ORVSTATERETIREMENT1";
    fn validate(&self) -> Result<(), StateError> {
        self.binding.validate()?;
        if self.revision == [0; 16] {
            return Err(StateError::Invalid);
        }
        Ok(())
    }
}
