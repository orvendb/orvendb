use crate::{DecisionError, DecisionScope};
use orven_dependency::DependencyValue;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionId {
    scope: DecisionScope,
    name: String,
}
impl DecisionId {
    pub fn generate(scope: DecisionScope) -> Result<Self, DecisionError> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| DecisionError::Invalid)?;
        Self::new(scope, &format!("dc_{:032x}", u128::from_be_bytes(bytes)))
    }
    pub fn new(scope: DecisionScope, name: &str) -> Result<Self, DecisionError> {
        let value = Self {
            scope,
            name: name.into(),
        };
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<(), DecisionError> {
        self.scope.validate().map_err(|_| DecisionError::Scope)?;
        let suffix = self
            .name
            .strip_prefix("dc_")
            .ok_or(DecisionError::Invalid)?;
        if suffix.len() != 32
            || !suffix
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(DecisionError::Invalid);
        }
        Ok(())
    }
    pub fn scope(&self) -> &DecisionScope {
        &self.scope
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn storage_prefix(scope: &DecisionScope) -> Result<Vec<u8>, DecisionError> {
        scope.validate().map_err(|_| DecisionError::Scope)?;
        let mut key = scope.branch().as_bytes().to_vec();
        key.push(0);
        Ok(key)
    }
    pub fn storage_key(&self) -> Result<Vec<u8>, DecisionError> {
        self.validate()?;
        let mut key = Self::storage_prefix(&self.scope)?;
        key.extend_from_slice(self.name.as_bytes());
        Ok(key)
    }
}
