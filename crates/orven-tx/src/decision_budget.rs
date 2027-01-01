use crate::decision_evidence::{evidence_access, evidence_return};
use crate::{DocumentSnapshot, TransactionError};
use orven_core::{
    cancellation::CancellationToken, clock::Timestamp, page::PageReader, value::DocumentValue as V,
};
use orven_decision::{
    BudgetEvidence, DecisionAuthorizer, DecisionError, DecisionEvidence, DecisionResource,
};
use orven_dependency::{DependencyIndexValue, DependencyIndexedSource, DependencyValue};
use std::collections::BTreeMap;
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub(crate) fn decision_index_records(
        &self,
        source: &DependencyIndexedSource,
        now: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<BTreeMap<String, [u8; 16]>, TransactionError> {
        source.validate()?;
        if source.scope != crate::dependency_scope(self.branch())? {
            return Err(DecisionError::Scope.into());
        }
        let bounds = source.selection.bounds(&source.index)?;
        let page = self
            .indexes()
            .scan(&source.index, &bounds, 256, None, cancel)?;
        if page.next.is_some() {
            return Err(DecisionError::Limit.into());
        }
        let collection = source.index.collection()?;
        let mut result = BTreeMap::new();
        let time = self.decision_lifecycle_time(now);
        for entry in page.entries {
            cancel.check()?;
            let document = self
                .comparison_record(&collection, &entry.record, cancel)?
                .filter(|d| !d.is_deleted())
                .ok_or(orven_index::IndexError::Mismatch)?;
            if self
                .lifecycle_status(&collection, &entry.record, &time, cancel)?
                .is_some_and(orven_lifecycle::EffectiveValidity::is_active)
                && result
                    .insert(entry.record.as_str().into(), document.revision().to_bytes())
                    .is_some()
            {
                return Err(orven_index::IndexError::Mismatch.into());
            }
        }
        Ok(result)
    }
    pub(crate) fn decision_budget_values(
        &self,
        budget: &BudgetEvidence,
        cancel: &CancellationToken,
    ) -> Result<BTreeMap<String, DependencyIndexValue>, TransactionError> {
        let collection = budget.constraint.source.index.collection()?;
        let mut values = BTreeMap::new();
        for record in budget.records.keys() {
            let id = record.parse().map_err(|_| DecisionError::Invalid)?;
            let document = self
                .comparison_record(&collection, &id, cancel)?
                .ok_or(DecisionError::Stale)?;
            let mut value = document.body().map(|b| b.value());
            for name in &budget.constraint.field {
                value = match value {
                    Some(V::Object(fields)) => fields.get(name),
                    _ => None,
                };
            }
            let value = value.ok_or(DecisionError::Stale)?;
            if !budget.within_bounds(value)? {
                return Err(DecisionError::Stale.into());
            }
            values.insert(record.clone(), DependencyIndexValue::new(value)?);
        }
        Ok(values)
    }
    pub fn capture_decision_budget(
        &self,
        constraint: orven_decision::BudgetConstraint,
        now: Timestamp,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<DecisionEvidence, TransactionError> {
        let resource = DecisionResource::Index {
            collection: constraint.source.index.collection()?.as_str().into(),
            name: constraint.source.index.name().into(),
        };
        let (actor, requirement) = evidence_access(authority, &constraint.source.scope, resource)?;
        let records = self.decision_index_records(&constraint.source, now, cancel)?;
        if records.is_empty() {
            return Err(DecisionError::Stale.into());
        }
        let mut budget = BudgetEvidence {
            constraint,
            records,
            values: BTreeMap::new(),
        };
        budget.values = self.decision_budget_values(&budget, cancel)?;
        budget.validate(&crate::dependency_scope(self.branch())?)?;
        evidence_return(authority, &actor, &requirement)?;
        Ok(DecisionEvidence::Budget(Box::new(budget)))
    }
}
