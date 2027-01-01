use crate::{LifecycleError, LifecycleValue};
use orven_core::Revision;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PolicyId(String);
impl PolicyId {
    pub fn new(value: &str) -> Result<Self, LifecycleError> {
        if value.is_empty()
            || value.len() > 64
            || !value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return Err(LifecycleError::Invalid);
        }
        Ok(Self(value.into()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for PolicyId {
    type Error = LifecycleError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(&value)
    }
}
impl From<PolicyId> for String {
    fn from(value: PolicyId) -> Self {
        value.0
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyReference {
    id: PolicyId,
    version: std::num::NonZeroU64,
    revision: [u8; 16],
}
impl PolicyReference {
    pub fn new(id: PolicyId, version: u64, revision: Revision) -> Result<Self, LifecycleError> {
        let result = Self {
            id,
            version: std::num::NonZeroU64::new(version).ok_or(LifecycleError::Invalid)?,
            revision: revision.to_bytes(),
        };
        result.validate()?;
        Ok(result)
    }
    pub fn id(&self) -> &PolicyId {
        &self.id
    }
    pub fn version(&self) -> u64 {
        self.version.get()
    }
    pub fn revision(&self) -> Revision {
        Revision::from_bytes(self.revision)
    }
}
impl LifecycleValue for PolicyReference {
    const FORMAT: &'static str = "ORVLCPOLREF1";
    fn validate(&self) -> Result<(), LifecycleError> {
        if self.revision == [0; 16] {
            return Err(LifecycleError::Invalid);
        }
        Ok(())
    }
}
