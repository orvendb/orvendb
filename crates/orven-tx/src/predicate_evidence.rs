use crate::{DocumentSnapshot, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{DependencyError, DependencyEvaluation, DependencyPredicate};
use std::collections::BTreeMap;
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyPredicateObservation {
    pub predicate: DependencyPredicate,
    pub records: BTreeMap<String, [u8; 16]>,
    pub reason: DependencyEvaluation,
    pub examined: usize,
}
impl DependencyPredicateObservation {
    pub fn is_satisfied(&self) -> bool {
        self.reason.is_satisfied()
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn evaluate_dependency_predicate(
        &self,
        predicate: &DependencyPredicate,
        cancel: &CancellationToken,
    ) -> Result<DependencyPredicateObservation, TransactionError> {
        self.evaluate_dependency_predicate_bounded(predicate, 4096, cancel)
    }
    pub fn evaluate_dependency_predicate_bounded(
        &self,
        predicate: &DependencyPredicate,
        maximum_entries: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyPredicateObservation, TransactionError> {
        use orven_dependency::DependencyValue;
        if !(1..=4096).contains(&maximum_entries) {
            return Err(DependencyError::Limit.into());
        }
        predicate.validate()?;
        if predicate.definition.id.scope() != &crate::dependency_scope(self.branch())? {
            return Err(DependencyError::Scope.into());
        }
        let source = &predicate.definition.source;
        let collection = source.index.collection()?;
        let exists = orven_catalog::CatalogView::new(self.reader, self.root())
            .collection(orven_catalog::CollectionSelector::Id(&collection), cancel)?
            .is_some_and(|c| !c.is_retired());
        let indexes = orven_index::IndexSnapshot::new(self.reader, self.root());
        if !exists
            || indexes
                .definition(&collection, source.index.name(), cancel)?
                .as_ref()
                != Some(&source.index)
        {
            return Ok(DependencyPredicateObservation {
                predicate: predicate.clone(),
                records: BTreeMap::new(),
                reason: DependencyEvaluation::IndexChanged,
                examined: 0,
            });
        }
        let bounds = source.selection.bounds(&source.index)?;
        let range = bounds.key_range()?;
        let mut records = BTreeMap::new();
        let mut cursor = None;
        let mut examined = 0usize;
        loop {
            cancel.check()?;
            let remaining = maximum_entries.saturating_sub(examined);
            if remaining == 0 {
                return Err(DependencyError::Limit.into());
            }
            let page = indexes.scan(
                &source.index,
                &bounds,
                remaining.min(256),
                cursor.as_ref(),
                cancel,
            )?;
            examined = examined.saturating_add(page.entries.len());
            if examined > maximum_entries {
                return Err(DependencyError::Limit.into());
            }
            for entry in page.entries {
                let document = self
                    .document(
                        &collection,
                        &entry.record,
                        orven_document::ValueLimits::default(),
                        cancel,
                    )?
                    .ok_or(DependencyError::Encoding)?;
                let values = source
                    .index
                    .values_key(&document)?
                    .ok_or(DependencyError::Encoding)?;
                let key = source.index.entry_key(&values, &entry.record)?;
                if key != entry.key
                    || !range.contains(&key)
                    || records
                        .insert(entry.record.as_str().into(), document.revision().to_bytes())
                        .is_some()
                {
                    return Err(DependencyError::Encoding.into());
                }
            }
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        let reason = if predicate.definition.requirement.satisfied(&records) {
            DependencyEvaluation::Satisfied
        } else {
            DependencyEvaluation::PredicateMismatch
        };
        Ok(DependencyPredicateObservation {
            predicate: predicate.clone(),
            records,
            reason,
            examined,
        })
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn evaluate_dependency_predicate(
        &mut self,
        predicate: &DependencyPredicate,
        cancel: &CancellationToken,
    ) -> Result<DependencyPredicateObservation, TransactionError> {
        self.evaluate_dependency_predicate_bounded(predicate, 4096, cancel)
    }
    pub fn evaluate_dependency_predicate_bounded(
        &mut self,
        predicate: &DependencyPredicate,
        maximum_entries: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyPredicateObservation, TransactionError> {
        use orven_dependency::DependencyValue;
        if !(1..=4096).contains(&maximum_entries) {
            return Err(DependencyError::Limit.into());
        }
        predicate.validate()?;
        if predicate.definition.id.scope() != &crate::dependency_scope(self.identity().branch())? {
            return Err(DependencyError::Scope.into());
        }
        let source = &predicate.definition.source;
        let collection = source.index.collection()?;
        let exists = self
            .collection(orven_catalog::CollectionSelector::Id(&collection), cancel)?
            .is_some();
        if !exists
            || self
                .index(&collection, source.index.name(), cancel)?
                .as_ref()
                != Some(&source.index)
        {
            return Ok(DependencyPredicateObservation {
                predicate: predicate.clone(),
                records: BTreeMap::new(),
                reason: DependencyEvaluation::IndexChanged,
                examined: 0,
            });
        }
        let snapshot = DocumentSnapshot::new(self.reader, &self.pin)?;
        let mut observed =
            snapshot.evaluate_dependency_predicate_bounded(predicate, maximum_entries, cancel)?;
        if observed.reason == DependencyEvaluation::IndexChanged {
            return Ok(observed);
        }
        let bounds = source.selection.bounds(&source.index)?;
        let range = bounds.key_range()?;
        let writes: Vec<_> = self
            .writes
            .iter()
            .filter(|w| {
                w.root.kind() == orven_catalog::RootKind::Collection
                    && w.root.name() == collection.as_str()
            })
            .map(|w| w.key.clone())
            .collect();
        observed.examined = observed.examined.saturating_add(writes.len());
        if observed.examined > maximum_entries {
            return Err(DependencyError::Limit.into());
        }
        for key in writes {
            cancel.check()?;
            let name = std::str::from_utf8(&key).map_err(|_| DependencyError::Encoding)?;
            let id: orven_core::RecordId = name.parse().map_err(|_| DependencyError::Encoding)?;
            observed.records.remove(name);
            if let Some(document) = self.document(
                &collection,
                &id,
                orven_document::ValueLimits::default(),
                cancel,
            )? && let Some(values) = source.index.values_key(&document)?
                && range.contains(&source.index.entry_key(&values, &id)?)
            {
                observed
                    .records
                    .insert(name.into(), document.revision().to_bytes());
            }
        }
        observed.reason = if predicate
            .definition
            .requirement
            .satisfied(&observed.records)
        {
            DependencyEvaluation::Satisfied
        } else {
            DependencyEvaluation::PredicateMismatch
        };
        Ok(observed)
    }
}
