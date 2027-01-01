use crate::{
    DependencyCondition, DependencyConditions, DependencyError, DependencyId,
    DependencyInvalidation, DependencyScope, DependencySource, DependencyTarget, DependencyValue,
};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyDefinition {
    pub id: DependencyId,
    pub source: DependencySource,
    pub target: DependencyTarget,
    pub conditions: DependencyConditions,
    pub on_invalid: DependencyInvalidation,
}
impl DependencyDefinition {
    pub fn validate_for(&self, scope: &DependencyScope) -> Result<(), DependencyError> {
        self.validate()?;
        if self.id.scope() != scope {
            return Err(DependencyError::Scope);
        }
        Ok(())
    }
    pub fn rebind(mut self, scope: DependencyScope) -> Result<Self, DependencyError> {
        self.validate()?;
        self.id = self.id.rebind(scope.clone())?;
        self.source.record = self.source.record.rebind(scope.clone())?;
        self.target.record = self.target.record.rebind(scope)?;
        self.validate()?;
        Ok(self)
    }
}
impl DependencyValue for DependencyDefinition {
    const FORMAT: &'static str = "ORVDEPDEFINITION1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.id.validate()?;
        self.target.validate_source(&self.source)?;
        self.conditions.validate()?;
        if self.id.scope() != self.source.record.scope() {
            return Err(DependencyError::Scope);
        }
        if self.source.record == self.target.record {
            return Err(DependencyError::Cycle);
        }
        if self.conditions.requires(DependencyCondition::Revision)
            != self.source.expected_revision.is_some()
        {
            return Err(DependencyError::Invalid);
        }
        Ok(())
    }
}
