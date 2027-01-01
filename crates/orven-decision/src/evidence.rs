use crate::{DecisionError, DecisionScope};
use orven_core::{CollectionId, RecordId};
use orven_dependency::DependencyValue;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DecisionEvidence {
    Exists {
        scope: DecisionScope,
        collection: String,
        record: String,
        present: bool,
    },
    Revision {
        scope: DecisionScope,
        collection: String,
        record: String,
        expected: [u8; 16],
        deleted: bool,
    },
}
impl DecisionEvidence {
    pub fn scope(&self) -> &DecisionScope {
        match self {
            Self::Revision { scope, .. } | Self::Exists { scope, .. } => scope,
        }
    }
    pub fn validate(&self, destination: &DecisionScope) -> Result<(), DecisionError> {
        self.scope().validate().map_err(|_| DecisionError::Scope)?;
        if self.scope() != destination {
            return Err(DecisionError::Scope);
        }
        match self {
            Self::Revision {
                collection, record, ..
            }
            | Self::Exists {
                collection, record, ..
            } => {
                collection
                    .parse::<CollectionId>()
                    .map_err(|_| DecisionError::Invalid)?;
                record
                    .parse::<RecordId>()
                    .map_err(|_| DecisionError::Invalid)?;
            }
        }
        Ok(())
    }
}
