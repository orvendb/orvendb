use crate::{
    DocumentSnapshot, LifecycleReadTime, Transaction, TransactionError,
    dependency_storage::dependency_scope,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyNode, DependencyObservation, DependencyRecord, evaluate_dependency_graph_seeded,
};
use orven_lifecycle::EffectiveValidity;
use std::collections::BTreeMap;
pub(crate) struct DependencyValidityMemo {
    clock: orven_core::clock::ClockContext,
    statuses: BTreeMap<DependencyRecord, Option<EffectiveValidity>>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub(crate) fn dependency_graph_evaluation(
        &self,
        time: &LifecycleReadTime,
        cancel: &CancellationToken,
    ) -> Result<BTreeMap<DependencyRecord, DependencyNode>, TransactionError> {
        self.check_lifecycle_time(time)?;
        let edges = self.dependency_graph_edges(cancel)?;
        let limits = self.dependency_graph_limits(cancel)?;
        let observations = self.predicate_observations(cancel)?;
        let plan =
            crate::predicate_plan::make_predicate_plan(&edges, &observations, limits, cancel)?;
        evaluate_dependency_graph_seeded(
            &edges,
            &plan.records,
            &plan.links,
            &plan.seeds,
            limits,
            cancel,
            |record| {
                let reference = record.reference()?;
                let present = orven_catalog::CatalogView::new(self.reader, self.root())
                    .collection(
                        orven_catalog::CollectionSelector::Id(reference.collection()),
                        cancel,
                    )?
                    .is_some_and(|c| !c.is_retired());
                let document = if present {
                    self.document(
                        reference.collection(),
                        reference.record(),
                        orven_document::ValueLimits::default(),
                        cancel,
                    )?
                } else {
                    None
                };
                let validity = if present {
                    self.base_lifecycle_status(
                        reference.collection(),
                        reference.record(),
                        time,
                        cancel,
                    )?
                } else {
                    None
                };
                Ok((
                    DependencyObservation {
                        present: document.is_some(),
                        revision: document.as_ref().map(|d| d.revision()),
                        validity,
                    },
                    self.dependency_state(record, cancel)?,
                ))
            },
        )
    }
    pub fn dependency_validity(
        &self,
        record: &DependencyRecord,
        time: &LifecycleReadTime,
        cancel: &CancellationToken,
    ) -> Result<Option<EffectiveValidity>, TransactionError> {
        self.check_lifecycle_time(time)?;
        record.validate_scope(&dependency_scope(self.branch())?)?;
        let reference = record.reference()?;
        let base =
            self.base_lifecycle_status(reference.collection(), reference.record(), time, cancel)?;
        if !base.is_some_and(EffectiveValidity::is_active) {
            return Ok(base);
        }
        {
            let cached = self
                .dependency_memo
                .lock()
                .map_err(|_| TransactionError::Poisoned)?;
            if let Some(memo) = cached.as_ref()
                && memo.clock == time.context()
            {
                if let Some(status) = memo.statuses.get(record) {
                    return Ok(*status);
                }
                drop(cached);
                return Ok(self
                    .dependency_state(record, cancel)?
                    .map(|s| s.status())
                    .or(base));
            }
        }
        let nodes = self.dependency_graph_evaluation(time, cancel)?;
        let mut statuses = BTreeMap::new();
        let mut bytes = 0usize;
        for (key, node) in nodes {
            use orven_dependency::DependencyValue;
            bytes = bytes
                .saturating_add(key.encode()?.len())
                .saturating_add(256);
            statuses.insert(key, node.status());
        }
        let status = statuses.get(record).copied();
        if bytes <= 4_194_304 {
            *self
                .dependency_memo
                .lock()
                .map_err(|_| TransactionError::Poisoned)? = Some(DependencyValidityMemo {
                clock: time.context(),
                statuses,
            });
        }
        if let Some(status) = status {
            return Ok(status);
        }
        Ok(self
            .dependency_state(record, cancel)?
            .map(|s| s.status())
            .or(base))
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn dependency_validity(
        &mut self,
        record: &DependencyRecord,
        cancel: &CancellationToken,
    ) -> Result<Option<EffectiveValidity>, TransactionError> {
        record.validate_scope(&dependency_scope(self.identity().branch())?)?;
        let reference = record.reference()?;
        let base =
            self.base_lifecycle_status(reference.collection(), reference.record(), cancel)?;
        if !base.is_some_and(EffectiveValidity::is_active) {
            return Ok(base);
        }
        if let Some(node) = self.dependency_graph_evaluation(cancel)?.get(record) {
            return Ok(node.status());
        }
        Ok(self
            .dependency_state(record, cancel)?
            .map(|s| s.status())
            .or(base))
    }
}
