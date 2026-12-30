use crate::{
    AggregateSpec, AggregateValue, BaselineSnapshot, CompactedChanges, ReferenceError, WorkContext,
};

impl BaselineSnapshot {
    pub(crate) fn check_delta(
        &self,
        changes: &CompactedChanges,
        work: &WorkContext,
    ) -> Result<AggregateValue, ReferenceError> {
        work.check()?;
        if changes.window().branch() != work.descriptor().branch()
            || changes.window().after_head().root() != work.descriptor().root()
            || changes.window().before_head().root() != self.root()
            || changes.collection() != self.query().collection()
            || work.descriptor().clock() != self.clock()
        {
            return Err(ReferenceError::Scope);
        }
        Ok(self.observed()?.ok_or(ReferenceError::ChangeChain)?.value)
    }
    pub fn correct_count(
        &self,
        changes: &CompactedChanges,
        work: &mut WorkContext,
    ) -> Result<u64, ReferenceError> {
        if !matches!(self.query().aggregate(), AggregateSpec::Count) {
            return Err(ReferenceError::TypeMismatch);
        }
        let AggregateValue::Count(mut value) = self.check_delta(changes, work)? else {
            return Err(ReferenceError::TypeMismatch);
        };
        for record in changes.records() {
            work.charge(2 * (1 + self.query().filter().cost()))?;
            let delta = record.contribution(self.query().filter(), self.query().aggregate())?;
            value = value
                .checked_sub(delta.removed().matched_rows())
                .and_then(|value| value.checked_add(delta.added().matched_rows()))
                .ok_or(ReferenceError::NumericOverflow)?;
        }
        work.check()?;
        Ok(value)
    }
}
