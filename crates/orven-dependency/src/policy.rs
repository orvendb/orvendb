use crate::{DependencyDefinition, DependencyError, DependencyScope, DependencyValue};
use orven_core::Revision;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyPolicyVersion {
    version: std::num::NonZeroU64,
    revision: [u8; 16],
}
impl DependencyPolicyVersion {
    pub fn new(version: u64, revision: Revision) -> Result<Self, DependencyError> {
        let policy = Self {
            version: std::num::NonZeroU64::new(version).ok_or(DependencyError::Invalid)?,
            revision: revision.to_bytes(),
        };
        policy.validate()?;
        Ok(policy)
    }
    pub fn version(&self) -> u64 {
        self.version.get()
    }
    pub fn revision(&self) -> Revision {
        Revision::from_bytes(self.revision)
    }
    pub fn next(&self, revision: Revision) -> Result<Self, DependencyError> {
        if revision == self.revision() {
            return Err(DependencyError::Conflict);
        }
        Self::new(
            self.version()
                .checked_add(1)
                .ok_or(DependencyError::Limit)?,
            revision,
        )
    }
}
impl DependencyValue for DependencyPolicyVersion {
    const FORMAT: &'static str = "ORVDEPPOLICY1";
    fn validate(&self) -> Result<(), DependencyError> {
        if self.revision == [0; 16] {
            return Err(DependencyError::Invalid);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyEdge {
    pub definition: DependencyDefinition,
    pub policy: DependencyPolicyVersion,
}
impl DependencyEdge {
    pub fn new(
        definition: DependencyDefinition,
        revision: Revision,
    ) -> Result<Self, DependencyError> {
        let edge = Self {
            definition,
            policy: DependencyPolicyVersion::new(1, revision)?,
        };
        edge.validate()?;
        Ok(edge)
    }
    pub fn replacement(
        &self,
        definition: DependencyDefinition,
        revision: Revision,
    ) -> Result<Self, DependencyError> {
        self.validate()?;
        if self.definition.id != definition.id {
            return Err(DependencyError::Scope);
        }
        let edge = Self {
            definition,
            policy: self.policy.next(revision)?,
        };
        edge.validate()?;
        Ok(edge)
    }
    pub fn decode_in_scope(bytes: &[u8], scope: DependencyScope) -> Result<Self, DependencyError> {
        let mut edge = Self::decode(bytes)?;
        edge.definition = edge.definition.rebind(scope)?;
        Ok(edge)
    }
}
impl DependencyValue for DependencyEdge {
    const FORMAT: &'static str = "ORVDEPEDGE1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.definition.validate()?;
        self.policy.validate()
    }
}
