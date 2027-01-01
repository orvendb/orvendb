use crate::{DependencyError, DependencyRecord, DependencySource, DependencyValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyTarget {
    pub record: DependencyRecord,
}
impl DependencyTarget {
    pub fn new(record: DependencyRecord) -> Result<Self, DependencyError> {
        record.validate()?;
        Ok(Self { record })
    }
    pub fn validate_source(&self, source: &DependencySource) -> Result<(), DependencyError> {
        self.validate()?;
        source.validate()?;
        if self.record.scope() != source.record.scope() {
            return Err(DependencyError::Scope);
        }
        Ok(())
    }
}
impl DependencyValue for DependencyTarget {
    const FORMAT: &'static str = "ORVDEPTARGET1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.record.validate()
    }
}
