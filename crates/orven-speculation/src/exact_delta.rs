use crate::{ContributionChange, ReferenceError, SumValue};
use orven_core::value::Decimal;
pub struct ExactDeltaAccumulator {
    matched: u64,
    numeric: u64,
    sum: crate::wide_sum::WideSum,
}
impl ExactDeltaAccumulator {
    pub fn new(matched: u64, value: SumValue) -> Result<Self, ReferenceError> {
        if value.sum.is_some() != (value.contributing_rows != 0) {
            return Err(ReferenceError::ChangeChain);
        }
        let mut sum = crate::wide_sum::WideSum::default();
        if let Some(value) = value.sum {
            sum.add(value, false)?;
        }
        Ok(Self {
            matched,
            numeric: value.contributing_rows,
            sum,
        })
    }
    pub fn apply(&mut self, change: ContributionChange) -> Result<(), ReferenceError> {
        let matched = self
            .matched
            .checked_sub(change.removed().matched_rows())
            .and_then(|n| n.checked_add(change.added().matched_rows()))
            .ok_or(ReferenceError::NumericOverflow)?;
        let numeric = self
            .numeric
            .checked_sub(change.removed().numeric_rows())
            .and_then(|n| n.checked_add(change.added().numeric_rows()))
            .ok_or(ReferenceError::NumericOverflow)?;
        if let Some(value) = change.removed().sum() {
            self.sum.add(value, true)?;
        }
        if let Some(value) = change.added().sum() {
            self.sum.add(value, false)?;
        }
        self.matched = matched;
        self.numeric = numeric;
        Ok(())
    }
    pub fn matched(&self) -> u64 {
        self.matched
    }
    pub fn sum(&self) -> Result<SumValue, ReferenceError> {
        let sum = self.sum.finish()?;
        if self.numeric == 0 && sum != Decimal::new(0, 0)? {
            return Err(ReferenceError::ChangeChain);
        }
        Ok(SumValue {
            sum: (self.numeric != 0).then_some(sum),
            contributing_rows: self.numeric,
        })
    }
}
