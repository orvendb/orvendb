use crate::{
    DependencyError, DependencyIndexedSource, DependencyRecord, DependencyScope, DependencyValue,
};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DependencyCauseSource {
    Record(DependencyRecord),
    Predicate(Box<DependencyIndexedSource>),
}
impl From<DependencyRecord> for DependencyCauseSource {
    fn from(value: DependencyRecord) -> Self {
        Self::Record(value)
    }
}
impl DependencyCauseSource {
    pub fn scope(&self) -> &DependencyScope {
        match self {
            Self::Record(r) => r.scope(),
            Self::Predicate(p) => &p.scope,
        }
    }
    pub fn validate_scope(&self, scope: &DependencyScope) -> Result<(), DependencyError> {
        match self {
            Self::Record(r) => r.validate_scope(scope),
            Self::Predicate(p) => {
                p.validate()?;
                if &p.scope != scope {
                    return Err(DependencyError::Scope);
                }
                Ok(())
            }
        }
    }
    pub fn rebind(&self, scope: DependencyScope) -> Result<Self, DependencyError> {
        match self {
            Self::Record(r) => Ok(Self::Record(r.rebind(scope)?)),
            Self::Predicate(p) => Ok(Self::Predicate(Box::new(p.as_ref().clone().rebind(scope)?))),
        }
    }
}
