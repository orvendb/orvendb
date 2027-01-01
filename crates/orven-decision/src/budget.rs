use crate::{DecisionError, DecisionScope};
use orven_core::{RecordId, value::DocumentValue as V};
use orven_dependency::{DependencyIndexValue, DependencyIndexedSource, DependencyValue};
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, collections::BTreeMap};
pub fn decision_numeric_order(left: &V, right: &V) -> Result<Ordering, DecisionError> {
    Ok(match (left, right) {
        (V::Integer(a), V::Integer(b)) => a.cmp(b),
        (V::Unsigned(a), V::Unsigned(b)) => a.cmp(b),
        (V::Float(a), V::Float(b)) => a
            .get()
            .partial_cmp(&b.get())
            .ok_or(DecisionError::Invalid)?,
        (V::Decimal(a), V::Decimal(b)) => orven_core::numeric::compare_decimal(*a, *b),
        _ => return Err(DecisionError::Invalid),
    })
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetConstraint {
    pub source: DependencyIndexedSource,
    pub field: Vec<String>,
    pub lower: Option<DependencyIndexValue>,
    pub upper: Option<DependencyIndexValue>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetEvidence {
    pub constraint: BudgetConstraint,
    pub records: BTreeMap<String, [u8; 16]>,
    pub values: BTreeMap<String, DependencyIndexValue>,
}
impl BudgetEvidence {
    pub fn within_bounds(&self, value: &V) -> Result<bool, DecisionError> {
        decision_numeric_order(value, value)?;
        if let Some(lower) = &self.constraint.lower
            && decision_numeric_order(value, &lower.value().map_err(|_| DecisionError::Invalid)?)?
                .is_lt()
        {
            return Ok(false);
        }
        if let Some(upper) = &self.constraint.upper
            && decision_numeric_order(value, &upper.value().map_err(|_| DecisionError::Invalid)?)?
                .is_gt()
        {
            return Ok(false);
        }
        Ok(true)
    }
    pub fn validate(&self, scope: &DecisionScope) -> Result<(), DecisionError> {
        self.constraint
            .source
            .validate()
            .map_err(|_| DecisionError::Invalid)?;
        if &self.constraint.source.scope != scope {
            return Err(DecisionError::Scope);
        }
        if self.constraint.field.is_empty()
            || self.constraint.field.len() > 32
            || self.records.is_empty()
            || self.records.len() > 256
            || self.values.len() != self.records.len()
            || (self.constraint.lower.is_none() && self.constraint.upper.is_none())
        {
            return Err(DecisionError::Invalid);
        }
        for name in &self.constraint.field {
            orven_document::check_field_name(name).map_err(|_| DecisionError::Invalid)?;
        }
        if let (Some(a), Some(b)) = (&self.constraint.lower, &self.constraint.upper)
            && decision_numeric_order(
                &a.value().map_err(|_| DecisionError::Invalid)?,
                &b.value().map_err(|_| DecisionError::Invalid)?,
            )?
            .is_gt()
        {
            return Err(DecisionError::Invalid);
        }
        for name in self.records.keys() {
            name.parse::<RecordId>()
                .map_err(|_| DecisionError::Invalid)?;
            let value = self
                .values
                .get(name)
                .ok_or(DecisionError::Invalid)?
                .value()
                .map_err(|_| DecisionError::Invalid)?;
            if !self.within_bounds(&value)? {
                return Err(DecisionError::Stale);
            }
        }
        Ok(())
    }
}
