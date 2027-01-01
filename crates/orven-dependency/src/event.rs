use crate::{DependencyError, DependencyRecord, DependencyScope, DependencyState, DependencyValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyEvent {
    pub record: DependencyRecord,
    pub origin_branch: String,
    pub transaction: String,
    pub sequence: u64,
    pub ordinal: u32,
    pub at_micros: i64,
    pub clock_mode: orven_lifecycle::ClockMode,
    pub before: Option<DependencyState>,
    pub after: Option<DependencyState>,
}
impl DependencyEvent {
    pub fn decode_in_scope(bytes: &[u8], scope: DependencyScope) -> Result<Self, DependencyError> {
        let mut event = Self::decode(bytes)?;
        event.record = event.record.rebind(scope.clone())?;
        event.before = event
            .before
            .map(|s| {
                s.encode()
                    .and_then(|b| DependencyState::decode_in_scope(&b, scope.clone()))
            })
            .transpose()?;
        event.after = event
            .after
            .map(|s| {
                s.encode()
                    .and_then(|b| DependencyState::decode_in_scope(&b, scope.clone()))
            })
            .transpose()?;
        event.validate()?;
        Ok(event)
    }
}
impl DependencyValue for DependencyEvent {
    const FORMAT: &'static str = "ORVDEPEVENT1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.record.validate()?;
        if self.sequence == 0
            || self.ordinal == 0
            || (self.before.is_none() && self.after.is_none())
            || self.before == self.after
            || self.origin_branch.len() != 35
            || !self.origin_branch.starts_with("br_")
            || !self.origin_branch.get(3..).is_some_and(|s| {
                s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            || self.transaction.len() != 35
            || !self.transaction.starts_with("tx_")
            || !self.transaction.get(3..).is_some_and(|s| {
                s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        {
            return Err(DependencyError::Invalid);
        }
        for state in self.before.iter().chain(&self.after) {
            state.validate()?;
            if state.record != self.record {
                return Err(DependencyError::Scope);
            }
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencySequence {
    pub value: u64,
}
impl DependencyValue for DependencySequence {
    const FORMAT: &'static str = "ORVDEPSEQ1";
    fn validate(&self) -> Result<(), DependencyError> {
        if self.value == 0 {
            return Err(DependencyError::Invalid);
        }
        Ok(())
    }
}
