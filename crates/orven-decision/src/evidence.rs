use crate::{DecisionError, DecisionScope};
use orven_core::{CollectionId, RecordId};
use orven_dependency::DependencyValue;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DecisionEvidence {
    Policy(Box<crate::DecisionPolicyEvidence>),
    Range(Box<crate::IndexedDecisionEvidence>),
    Count(Box<crate::IndexedDecisionEvidence>),
    Budget(Box<crate::BudgetEvidence>),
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
            Self::Policy(evidence) => &evidence.scope,
            Self::Budget(evidence) => &evidence.constraint.source.scope,
            Self::Count(evidence) | Self::Range(evidence) => &evidence.source.scope,
            Self::Revision { scope, .. } | Self::Exists { scope, .. } => scope,
        }
    }
    pub fn validate(&self, destination: &DecisionScope) -> Result<(), DecisionError> {
        self.scope().validate().map_err(|_| DecisionError::Scope)?;
        if self.scope() != destination {
            return Err(DecisionError::Scope);
        }
        match self {
            Self::Policy(evidence) => evidence.validate(destination)?,
            Self::Budget(evidence) => evidence.validate(destination)?,
            Self::Count(evidence) => evidence.validate(destination)?,
            Self::Range(evidence) => {
                evidence.validate(destination)?;
                if !matches!(
                    evidence.source.selection,
                    orven_dependency::DependencyIndexSelection::Range { .. }
                ) {
                    return Err(DecisionError::Invalid);
                }
            }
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

impl DecisionEvidence {
    pub fn required_reads(&self) -> Result<Vec<crate::DecisionResource>, DecisionError> {
        use crate::DecisionResource;
        let index_reads = |source: &orven_dependency::DependencyIndexedSource,
                           records: &std::collections::BTreeMap<String, [u8; 16]>|
         -> Result<Vec<DecisionResource>, DecisionError> {
            let collection = source
                .index
                .collection()
                .map_err(|_| DecisionError::Invalid)?
                .as_str()
                .to_owned();
            let mut result = vec![DecisionResource::Index {
                collection: collection.clone(),
                name: source.index.name().into(),
            }];
            result.extend(records.keys().map(|record| DecisionResource::Record {
                collection: collection.clone(),
                record: record.clone(),
            }));
            Ok(result)
        };
        Ok(match self {
            Self::Revision {
                collection, record, ..
            }
            | Self::Exists {
                collection, record, ..
            } => vec![DecisionResource::Record {
                collection: collection.clone(),
                record: record.clone(),
            }],
            Self::Budget(evidence) => index_reads(&evidence.constraint.source, &evidence.records)?,
            Self::Count(evidence) | Self::Range(evidence) => {
                index_reads(&evidence.source, &evidence.records)?
            }
            Self::Policy(evidence) => vec![DecisionResource::Policy {
                root: evidence.root.clone(),
                key: evidence.key.clone(),
            }],
        })
    }
}
