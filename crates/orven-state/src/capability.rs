use crate::StateError;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StateCapability(String);
impl StateCapability {
    pub fn new(value: &str) -> Result<Self, StateError> {
        let capability = Self(value.into());
        capability.validate()?;
        Ok(capability)
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn validate(&self) -> Result<(), StateError> {
        if self.0.is_empty()
            || self.0.len() > 64
            || !self
                .0
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'_' | b'-'))
        {
            return Err(StateError::Invalid);
        }
        Ok(())
    }
}
