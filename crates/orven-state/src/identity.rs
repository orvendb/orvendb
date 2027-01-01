use crate::{StateError, StateValue};
use orven_core::CollectionId;
pub use orven_dependency::DependencyScope as StateScope;
use orven_dependency::{DependencyScope, DependencyValue};
use serde::{Deserialize, Serialize};
pub(crate) fn check_name(name: &str) -> Result<(), StateError> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(StateError::Invalid);
    }
    Ok(())
}
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateMachineId {
    scope: DependencyScope,
    collection: String,
    name: String,
}
impl StateMachineId {
    pub fn new(
        scope: StateScope,
        collection: &CollectionId,
        name: &str,
    ) -> Result<Self, StateError> {
        let id = Self {
            scope,
            collection: collection.as_str().into(),
            name: name.into(),
        };
        id.validate()?;
        Ok(id)
    }
    pub fn scope(&self) -> &StateScope {
        &self.scope
    }
    pub fn collection(&self) -> Result<CollectionId, StateError> {
        self.collection.parse().map_err(|_| StateError::Invalid)
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn rebind(&self, scope: StateScope) -> Result<Self, StateError> {
        self.validate()?;
        if !self.scope.same_database(&scope) {
            return Err(StateError::Scope);
        }
        Self::new(scope, &self.collection()?, &self.name)
    }
}
impl StateValue for StateMachineId {
    const FORMAT: &'static str = "ORVSTATEMACHINEID1";
    fn validate(&self) -> Result<(), StateError> {
        self.scope.validate().map_err(|_| StateError::Scope)?;
        self.collection()?;
        check_name(&self.name)
    }
}
