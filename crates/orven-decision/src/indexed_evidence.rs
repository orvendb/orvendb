use crate::{DecisionError, DecisionScope};
use orven_dependency::{DependencyIndexedSource, DependencyValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexedDecisionEvidence {
    pub source: DependencyIndexedSource,
    pub minimum: u16,
    pub maximum: u16,
    pub records: BTreeMap<String, [u8; 16]>,
}
impl IndexedDecisionEvidence {
    pub fn validate(&self, scope: &DecisionScope) -> Result<(), DecisionError> {
        self.source.validate().map_err(|_| DecisionError::Invalid)?;
        if &self.source.scope != scope {
            return Err(DecisionError::Scope);
        }
        if self.minimum > self.maximum || self.maximum > 256 || self.records.len() > 256 {
            return Err(DecisionError::Limit);
        }
        if self.records.len() < usize::from(self.minimum)
            || self.records.len() > usize::from(self.maximum)
        {
            return Err(DecisionError::Stale);
        }
        for record in self.records.keys() {
            record
                .parse::<orven_core::RecordId>()
                .map_err(|_| DecisionError::Invalid)?;
        }
        Ok(())
    }
}
