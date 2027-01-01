use crate::StateError;
use orven_core::clock::ClockContext;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateTimeGuard {
    pub not_before: Option<i64>,
    pub before: Option<i64>,
}
impl StateTimeGuard {
    pub fn validate(&self) -> Result<(), StateError> {
        if (self.not_before.is_none() && self.before.is_none())
            || self
                .not_before
                .zip(self.before)
                .is_some_and(|(a, b)| a >= b)
        {
            return Err(StateError::Invalid);
        }
        Ok(())
    }
    pub fn evaluate(&self, clock: ClockContext) -> Result<bool, StateError> {
        self.validate()?;
        if matches!(clock, ClockContext::Pinned(_)) {
            return Err(StateError::Denied);
        }
        let now = clock.effective_time().unix_micros();
        Ok(self.not_before.is_none_or(|start| now >= start)
            && self.before.is_none_or(|end| now < end))
    }
}
