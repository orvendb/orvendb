use crate::{
    Transaction, TransactionAccess, TransactionCoordinator, TransactionError, TransactionLimits,
};
use orven_catalog::{CatalogRoots, RootKey};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_index::{IndexBounds, IndexDefinition, IndexError, IndexPage, IndexSnapshot};
use orven_storage::tree::{LookupValue, TreeRoot};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IsolationMode {
    Snapshot,
    Validated,
}
impl IsolationMode {
    pub fn contract(self) -> &'static str {
        match self {
            Self::Snapshot => {
                "Pinned immutable snapshot; writes reject any changed branch head. No automatic retry or merge."
            }
            Self::Validated => {
                "Pinned immutable snapshot with bounded point and index-entry predicate observations; sparse indexes omit absent fields. Validation rejects any changed branch head, including unrelated writes. No serializable isolation claim."
            }
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct TransactionOptions {
    pub access: TransactionAccess,
    pub isolation: IsolationMode,
    pub limits: TransactionLimits,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictCategory {
    PointRead,
    ExactKey,
    Range,
    Count,
    UniqueReservation,
    BranchHead,
}
pub struct PredicateObservation {
    pub(crate) definition: IndexDefinition,
    pub(crate) bounds: IndexBounds,
    pub(crate) category: ConflictCategory,
}
impl PredicateObservation {
    pub fn category(&self) -> ConflictCategory {
        self.category
    }
    pub fn definition(&self) -> &IndexDefinition {
        &self.definition
    }
    pub fn bounds(&self) -> &IndexBounds {
        &self.bounds
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn isolation(&self) -> IsolationMode {
        self.isolation
    }
    pub fn predicates(&self) -> &[PredicateObservation] {
        &self.predicates
    }
    fn observe_predicate(
        &mut self,
        definition: &IndexDefinition,
        bounds: &IndexBounds,
        category: ConflictCategory,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if self.isolation != IsolationMode::Validated {
            return Err(TransactionError::IsolationRequired);
        }
        bounds.check_generation(definition)?;
        IndexSnapshot::new(self.reader, self.snapshot_root()).checked_root(definition, cancel)?;
        if self
            .predicates
            .iter()
            .any(|p| p.definition == *definition && p.bounds == *bounds && p.category == category)
        {
            return Ok(());
        }
        let bytes =
            size_of::<PredicateObservation>() + definition.encode()?.len() + bounds.memory_bytes();
        if self.reads.len().saturating_add(self.predicates.len()) >= self.limits.maximum_keys()
            || self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes()
        {
            return Err(TransactionError::Limit);
        }
        self.predicates.try_reserve(1)?;
        self.predicates.push(PredicateObservation {
            definition: definition.clone(),
            bounds: bounds.clone(),
            category,
        });
        self.read_bytes += bytes;
        Ok(())
    }
    pub fn guard_index_range(
        &mut self,
        definition: &IndexDefinition,
        bounds: &IndexBounds,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<IndexPage, TransactionError> {
        self.observe_predicate(definition, bounds, ConflictCategory::Range, cancel)?;
        Ok(IndexSnapshot::new(self.reader, self.snapshot_root())
            .scan(definition, bounds, maximum, None, cancel)?)
    }
    pub fn guard_index_key(
        &mut self,
        definition: &IndexDefinition,
        values: &[Option<&orven_core::value::DocumentValue>],
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<IndexPage, TransactionError> {
        let bounds = IndexBounds::equality(definition, values)?;
        self.observe_predicate(definition, &bounds, ConflictCategory::ExactKey, cancel)?;
        Ok(IndexSnapshot::new(self.reader, self.snapshot_root())
            .scan(definition, &bounds, maximum, None, cancel)?)
    }
    pub fn guard_index_count(
        &mut self,
        definition: &IndexDefinition,
        bounds: &IndexBounds,
        maximum_entries: usize,
        cancel: &CancellationToken,
    ) -> Result<u64, TransactionError> {
        if maximum_entries == 0 || maximum_entries > self.limits.maximum_keys() {
            return Err(TransactionError::Limit);
        }
        self.observe_predicate(definition, bounds, ConflictCategory::Count, cancel)?;
        let snapshot = IndexSnapshot::new(self.reader, self.snapshot_root());
        let mut count = 0usize;
        let mut cursor = None;
        loop {
            let page = snapshot.scan(definition, bounds, 256, cursor.as_ref(), cancel)?;
            count = count
                .checked_add(page.entries.len())
                .filter(|c| *c <= maximum_entries)
                .ok_or(TransactionError::Limit)?;
            cursor = page.next;
            if cursor.is_none() {
                return Ok(count as u64);
            }
        }
    }
    pub fn reserve_unique(
        &mut self,
        definition: &IndexDefinition,
        values: &[Option<&orven_core::value::DocumentValue>],
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if !definition.unique() || (definition.sparse() && values.iter().any(Option::is_none)) {
            return Err(IndexError::Definition.into());
        }
        let bounds = IndexBounds::equality(definition, values)?;
        self.observe_predicate(
            definition,
            &bounds,
            ConflictCategory::UniqueReservation,
            cancel,
        )?;
        if !IndexSnapshot::new(self.reader, self.snapshot_root())
            .scan(definition, &bounds, 1, None, cancel)?
            .entries
            .is_empty()
        {
            return Err(IndexError::Unique.into());
        }
        Ok(())
    }
    pub(crate) fn classify_stale(
        &self,
        current: &TreeRoot,
        cancel: &CancellationToken,
    ) -> Result<TransactionError, TransactionError> {
        if self.isolation == IsolationMode::Validated {
            let before = CatalogRoots::load(self.reader, self.snapshot_root(), cancel)?;
            let after = CatalogRoots::load(self.reader, current, cancel)?;
            for predicate in &self.predicates {
                let key = predicate.definition.root_key()?;
                if before.get(&key) != after.get(&key) {
                    return Ok(TransactionError::IsolationConflict(predicate.category));
                }
            }
            for observation in &self.reads {
                let read = |roots: &CatalogRoots| -> Result<Option<LookupValue>, TransactionError> {
                    roots
                        .get(observation.root_key())
                        .map(|root| {
                            self.reader
                                .lookup_root(root, observation.key(), cancel)
                                .map_err(TransactionError::from)
                        })
                        .transpose()
                        .map(Option::flatten)
                };
                if !same_value(read(&before)?, read(&after)?) {
                    return Ok(TransactionError::IsolationConflict(
                        ConflictCategory::PointRead,
                    ));
                }
            }
        }
        Ok(TransactionError::StaleHead)
    }
    pub fn collection_route(
        &mut self,
        scope: &orven_core::scope::DatabaseScope,
        collection: &orven_core::CollectionId,
        cancel: &CancellationToken,
    ) -> Result<RootKey, TransactionError> {
        if scope != self.identity().branch().database() {
            return Err(TransactionError::ScopeMismatch);
        }
        Ok(self
            .document_metadata(collection, cancel)?
            .data_root_key()?)
    }
}
fn same_value(left: Option<LookupValue>, right: Option<LookupValue>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(LookupValue::Inline(a)), Some(LookupValue::Inline(b))) => a == b,
        (Some(LookupValue::Overflow(a)), Some(LookupValue::Overflow(b))) => a == b,
        _ => false,
    }
}
impl TransactionCoordinator {
    pub fn validate_snapshot_reads<R: PageReader + ?Sized>(
        &self,
        transaction: &Transaction<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if transaction.isolation() != IsolationMode::Validated {
            return Err(TransactionError::IsolationRequired);
        }
        self.check_admission(transaction)?;
        match self
            .registry
            .check_head(transaction.expected_head(), cancel)
        {
            Ok(()) => Ok(()),
            Err(orven_branch::BranchError::StaleHead) => {
                let current = self
                    .registry
                    .pin_reader(transaction.identity().branch(), cancel)?;
                let error = transaction.classify_stale(current.root(), cancel)?;
                current.release()?;
                Err(error)
            }
            Err(error) => Err(error.into()),
        }
    }
}
