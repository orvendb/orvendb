use crate::{DependencyError, DependencySource, DependencyValue};
use orven_core::Revision;
use orven_lifecycle::EffectiveValidity;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum DependencyCondition {
    Exists,
    Revision,
    Valid,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DependencyObservation {
    pub present: bool,
    pub revision: Option<Revision>,
    pub validity: Option<EffectiveValidity>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DependencyEvaluation {
    PredicateMismatch,
    IndexChanged,
    Satisfied,
    MissingSource,
    RevisionChanged,
    IneffectiveSource,
}
impl DependencyEvaluation {
    pub fn is_satisfied(self) -> bool {
        self == Self::Satisfied
    }
}
impl DependencyCondition {
    pub fn evaluate(
        self,
        source: &DependencySource,
        observed: DependencyObservation,
    ) -> Result<DependencyEvaluation, DependencyError> {
        source.validate()?;
        if self == Self::Revision && source.required_revision().is_none() {
            return Err(DependencyError::Invalid);
        }
        if !observed.present {
            return Ok(DependencyEvaluation::MissingSource);
        }
        if observed.revision.is_none() {
            return Err(DependencyError::Evidence);
        }
        match self {
            Self::Exists => Ok(DependencyEvaluation::Satisfied),
            Self::Valid => {
                let validity = observed.validity.ok_or(DependencyError::Evidence)?;
                Ok(if validity.is_active() {
                    DependencyEvaluation::Satisfied
                } else {
                    DependencyEvaluation::IneffectiveSource
                })
            }
            Self::Revision => {
                let expected = source.required_revision().ok_or(DependencyError::Invalid)?;
                Ok(if observed.revision == Some(expected) {
                    DependencyEvaluation::Satisfied
                } else {
                    DependencyEvaluation::RevisionChanged
                })
            }
        }
    }
}
