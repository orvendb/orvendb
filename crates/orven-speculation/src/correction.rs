use crate::{
    AggregateSpec, AggregateValue, BaselineSnapshot, CompactedChanges, ReferenceError, WorkContext,
};

impl BaselineSnapshot {
    pub fn correct_sum(
        &self,
        changes: &CompactedChanges,
        work: &mut WorkContext,
    ) -> Result<crate::SumValue, ReferenceError> {
        if !matches!(self.query().aggregate(), AggregateSpec::Sum { .. }) {
            return Err(ReferenceError::TypeMismatch);
        }
        let AggregateValue::Sum(baseline) = self.check_delta(changes, work)? else {
            return Err(ReferenceError::TypeMismatch);
        };
        let mut sum = crate::wide_sum::WideSum::default();
        if let Some(value) = baseline.sum {
            sum.add(value, false)?;
        }
        let mut count = baseline.contributing_rows;
        for record in changes.records() {
            work.charge(2 * (2 + self.query().filter().cost()))?;
            let delta = record.contribution(self.query().filter(), self.query().aggregate())?;
            count = count
                .checked_sub(delta.removed().numeric_rows())
                .and_then(|count| count.checked_add(delta.added().numeric_rows()))
                .ok_or(ReferenceError::NumericOverflow)?;
            if let Some(value) = delta.removed().sum() {
                sum.add(value, true)?;
            }
            if let Some(value) = delta.added().sum() {
                sum.add(value, false)?;
            }
        }
        work.check()?;
        let value = sum.finish()?;
        if !self.is_valid() {
            return Err(ReferenceError::Scope);
        }
        if count == 0 && value.coefficient() != 0 {
            return Err(ReferenceError::ChangeChain);
        }
        Ok(crate::SumValue {
            sum: if count == 0 { None } else { Some(value) },
            contributing_rows: count,
        })
    }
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
        if !self.is_valid() {
            return Err(ReferenceError::Scope);
        }
        Ok(value)
    }
}
