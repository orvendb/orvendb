use crate::{
    DependencyCondition, DependencyError, DependencyEvaluation, DependencyObservation,
    DependencySource, DependencyValue,
};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyConditions {
    all: Vec<DependencyCondition>,
}
impl DependencyConditions {
    pub fn new(mut all: Vec<DependencyCondition>) -> Result<Self, DependencyError> {
        all.sort();
        let conditions = Self { all };
        conditions.validate()?;
        Ok(conditions)
    }
    pub fn all(&self) -> &[DependencyCondition] {
        &self.all
    }
    pub fn requires(&self, condition: DependencyCondition) -> bool {
        self.all.contains(&condition)
    }
    pub fn evaluate(
        &self,
        source: &DependencySource,
        observed: DependencyObservation,
    ) -> Result<DependencyEvaluation, DependencyError> {
        self.validate()?;
        for condition in &self.all {
            let result = condition.evaluate(source, observed)?;
            if !result.is_satisfied() {
                return Ok(result);
            }
        }
        Ok(DependencyEvaluation::Satisfied)
    }
}
impl DependencyValue for DependencyConditions {
    const FORMAT: &'static str = "ORVDEPCONDITIONS1";
    fn validate(&self) -> Result<(), DependencyError> {
        if self.all.is_empty()
            || self.all.len() > 3
            || self.all.windows(2).any(|w| !matches!(w,[a,b] if a<b))
        {
            return Err(DependencyError::Invalid);
        }
        Ok(())
    }
}
